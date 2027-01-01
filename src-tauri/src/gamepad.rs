// OmniDeck — controller input (the *real* input path we ship, proven in M0 inside gamescope
// on NVIDIA): gilrs reads evdev on a dedicated std thread (gilrs is !Send, so it cannot live
// in a tokio task) and forwards typed events to the webview via Tauri events.
use crate::pad_style::{self, PadStyle, PadStyles};
use serde::Serialize;
use std::collections::HashMap;
use std::hash::Hash;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tauri::Emitter;

/// One gesture across all connected controllers. A second pad's release cannot dismiss the
/// first pad's hold, and the hold event fires only once even if two buttons remain down.
struct GuideGesture<Id> {
    pressed: HashMap<Id, Instant>,
    held: bool,
}

impl<Id: Eq + Hash> GuideGesture<Id> {
    fn new() -> Self { Self { pressed: HashMap::new(), held: false } }

    fn press(&mut self, id: Id, now: Instant) {
        if self.pressed.is_empty() { self.held = false; }
        self.pressed.entry(id).or_insert(now);
    }

    fn release(&mut self, id: &Id) -> bool {
        let was_pressed = self.pressed.remove(id).is_some();
        was_pressed && self.pressed.is_empty() && !self.held
    }

    fn disconnect(&mut self, id: &Id) { self.pressed.remove(id); }

    fn tick(&mut self, now: Instant, threshold: Duration) -> bool {
        if self.held || !self.pressed.values().any(|t| now.duration_since(*t) >= threshold) {
            return false;
        }
        self.held = true;
        true
    }
}

#[derive(Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
struct GamepadEvent {
    kind: String,
    code: String,
    value: f32,
    gamepad: String,
    name: String,
}

/// Set by `notify_activity`, consumed (swap-to-false) once per gamepad-loop tick. Lets
/// non-pad input reset the screensaver idle clock without the loop owning any other
/// input device.
static EXTERNAL_ACTIVITY: AtomicBool = AtomicBool::new(false);

/// Non-pad user activity (keyboard/mouse in the webview). The frontend does not call it: the
/// screensaver overlay sees its own DOM input and ignores an `idle` that contradicts it. See
/// the idle-detection comment in `gamepad_loop` for what this does and doesn't cover.
#[tauri::command]
pub fn notify_activity() {
    EXTERNAL_ACTIVITY.store(true, Ordering::Relaxed);
}

/// Synthetic pad input (the phone remote, remote.rs): emit the same `gamepad-event`
/// press/release pair a physical button produces — `code` uses gilrs debug names
/// ("DPadUp", "South", …) so the webview's existing input handling can't tell the
/// difference and no new frontend path is needed.
pub fn emit_synthetic_button(handle: &tauri::AppHandle, code: &str) {
    // Remote presses bypass gilrs, so they'd never reset the screensaver's idle clock —
    // count them as external activity like DOM input.
    EXTERNAL_ACTIVITY.store(true, Ordering::Relaxed);
    for (kind, value) in [("button_pressed", 1.0), ("button_released", 0.0)] {
        let _ = handle.emit(
            "gamepad-event",
            GamepadEvent {
                kind: kind.into(),
                code: code.into(),
                value,
                gamepad: "remote".into(),
                name: "Phone Remote".into(),
            },
        );
    }
}

/// Set to `1` to accept virtual (uinput) pads even while a physical pad is connected — the
/// nested-session harness drives OmniDeck with its own uinput pad (examples/virtual-pad.rs).
const ALLOW_VIRTUAL_PADS_ENV: &str = "OMNIDECK_ALLOW_VIRTUAL_PADS";

/// One evdev input device as sysfs describes it: the kernel name plus USB-style ids, and
/// whether it hangs off `/devices/virtual/input/` (uinput — Steam Input's "Microsoft X-Box 360
/// pad 0", InputPlumber, our own harness pad) rather than real hardware.
#[derive(Debug, Clone, PartialEq, Eq)]
struct InputDev {
    name: String,
    vendor: Option<u16>,
    product: Option<u16>,
    is_virtual: bool,
}

/// Does a RESOLVED sysfs path (`realpath /sys/class/input/eventN`) belong to a virtual
/// device? uinput devices are parented at `/sys/devices/virtual/input/inputN`; real pads sit
/// under their bus (`/sys/devices/pci…/usb…`, `…/bluetooth/…`, `…/hid…`). BlueZ's userspace
/// HID puts real Bluetooth pads under `/sys/devices/virtual/misc/uhid/`, so matching all of
/// `/devices/virtual/` would drop them.
fn is_virtual_sysfs_path(resolved: &std::path::Path) -> bool {
    resolved
        .to_string_lossy()
        .contains("/devices/virtual/input/")
}

/// Every `eventN` under `class_dir` (normally `/sys/class/input`), resolved and identified.
/// Unreadable entries are skipped — this only ever narrows what we filter, never widens it.
fn scan_input_devices(class_dir: &std::path::Path) -> Vec<InputDev> {
    let Ok(rd) = std::fs::read_dir(class_dir) else {
        return Vec::new();
    };
    let hex_id = |dev: &std::path::Path, f: &str| -> Option<u16> {
        let s = std::fs::read_to_string(dev.join("id").join(f)).ok()?;
        u16::from_str_radix(s.trim(), 16).ok()
    };
    let mut out = Vec::new();
    for e in rd.flatten() {
        if !e.file_name().to_string_lossy().starts_with("event") {
            continue;
        }
        let Ok(resolved) = std::fs::canonicalize(e.path()) else {
            continue;
        };
        // eventN/device -> the parent inputN node, which carries name and id/.
        let dev = e.path().join("device");
        let Ok(name) = std::fs::read_to_string(dev.join("name")) else {
            continue;
        };
        out.push(InputDev {
            name: name.trim_end_matches('\n').to_string(),
            vendor: hex_id(&dev, "vendor"),
            product: hex_id(&dev, "product"),
            is_virtual: is_virtual_sysfs_path(&resolved),
        });
    }
    out
}

/// Is the gilrs pad `(os_name, vendor, product)` ONLY backed by virtual evdev devices?
/// gilrs does not expose the device path, so match by kernel name + ids. Ambiguity resolves
/// toward "physical": a pad is virtual only when at least one device matches and every
/// match is virtual, so a real pad that happens to share a name is never dropped.
fn pad_is_virtual(
    name: &str,
    vendor: Option<u16>,
    product: Option<u16>,
    devs: &[InputDev],
) -> bool {
    let id_ok =
        |want: Option<u16>, got: Option<u16>| want.is_none() || got.is_none() || want == got;
    let mut matches = devs
        .iter()
        .filter(|d| d.name == name && id_ok(vendor, d.vendor) && id_ok(product, d.product))
        .peekable();
    matches.peek().is_some() && matches.all(|d| d.is_virtual)
}

/// Drop events from a virtual pad while a physical one is connected. Steam Input re-emits
/// the physical pad it is reading through a uinput "Microsoft X-Box 360 pad 0"; gilrs opens
/// both, so every Steam-forwarded press arrived twice (seen on a couch box) — and a doubled Guide
/// tap is two `guide-tap`s, i.e. the deck opening and closing again. A virtual pad that is
/// the ONLY pad (InputPlumber on a handheld hides the real device behind one) still works,
/// and `OMNIDECK_ALLOW_VIRTUAL_PADS=1` keeps them all.
pub fn ignore_virtual_pad(is_virtual: bool, any_physical: bool, allow_virtual: bool) -> bool {
    is_virtual && any_physical && !allow_virtual
}

/// Below this an axis (or analog button) counts as centred. Under every downstream deadzone
/// (navpad pointer 0.15, navpad stick release 0.35, frontend stick 0.6), so the event that
/// brings an axis under it reads as "neutral" everywhere it lands.
const AXIS_REST: f32 = 0.1;

/// One control on a pad whose press/deflection was delivered downstream and has not yet been
/// released/centred.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Control {
    Button(gilrs::Button),
    Analog(gilrs::Button),
    Axis(gilrs::Axis),
}

/// The part of a gilrs event the source filter needs. gilrs events carry an `ev::Code` with
/// no public constructor, so the filter works on this instead and stays unit-testable.
#[derive(Debug, Clone, Copy, PartialEq)]
enum PadInput {
    Press(gilrs::Button),
    Release(gilrs::Button),
    Value(gilrs::Button, f32),
    Axis(gilrs::Axis, f32),
    Other,
}

impl PadInput {
    fn of(event: &gilrs::EventType) -> Self {
        use gilrs::EventType as G;
        match *event {
            G::ButtonPressed(b, _) => PadInput::Press(b),
            G::ButtonReleased(b, _) => PadInput::Release(b),
            G::ButtonChanged(b, v, _) => PadInput::Value(b, v),
            G::AxisChanged(a, v, _) => PadInput::Axis(a, v),
            _ => PadInput::Other,
        }
    }
}

struct PadSlot {
    is_virtual: bool,
    /// Controls delivered downstream and still down. A pad that becomes ignored (a physical
    /// pad hot-plugged next to it) keeps delivering the closing event for each of these.
    held: Vec<Control>,
}

impl PadSlot {
    fn latch(&mut self, c: Control) {
        if !self.held.contains(&c) {
            self.held.push(c);
        }
    }

    fn unlatch(&mut self, c: Control) -> bool {
        let before = self.held.len();
        self.held.retain(|&h| h != c);
        self.held.len() != before
    }

    /// An analog value (stick, trigger) latches while off-centre and unlatches on the event
    /// that brings it back under `AXIS_REST`; on an ignored pad only a latched control gets
    /// through, up to and including that centring event.
    fn analog(&mut self, c: Control, v: f32, ignored: bool) -> bool {
        let off_centre = v.abs() >= AXIS_REST;
        if ignored {
            if !self.held.contains(&c) {
                return false;
            }
            if !off_centre {
                self.unlatch(c);
            }
        } else if off_centre {
            self.latch(c);
        } else {
            self.unlatch(c);
        }
        true
    }
}

/// Which pads' events reach Guide handling, the navpad bridge and the webview (policy in
/// `ignore_virtual_pad`). Eligibility can flip while a control is down: Steam Input's virtual
/// pad is the only pad, the user presses Guide (or holds a D-pad direction, deflects a stick),
/// and the physical pad connects before the release. Dropping that release would leave
/// Guide pressed until the hold threshold fires `guide-hold`, the frontend D-pad/stick
/// auto-repeat running, and the navpad pointer drifting. So a control delivered while its
/// pad was accepted keeps delivering until it is released or centred, whatever happens to
/// the pad's eligibility in between; everything else from an ignored pad is dropped.
struct PadFilter<Id> {
    allow_virtual: bool,
    pads: HashMap<Id, PadSlot>,
}

impl<Id: Eq + Hash> PadFilter<Id> {
    fn new(allow_virtual: bool) -> Self {
        Self {
            allow_virtual,
            pads: HashMap::new(),
        }
    }

    fn any_physical(&self) -> bool {
        self.pads.values().any(|p| !p.is_virtual)
    }

    /// A pad appeared (or reappeared under a reused id): nothing on it is down yet.
    fn connect(&mut self, id: Id, is_virtual: bool) {
        self.pads.insert(
            id,
            PadSlot {
                is_virtual,
                held: Vec::new(),
            },
        );
    }

    /// A pad went away. Its Disconnected is delivered when the pad was accepted, or when it
    /// still had controls down, so Guide handling can drop that pad's pending press.
    fn disconnect(&mut self, id: &Id) -> bool {
        let Some(slot) = self.pads.remove(id) else {
            return true;
        };
        !slot.held.is_empty()
            || !ignore_virtual_pad(slot.is_virtual, self.any_physical(), self.allow_virtual)
    }

    /// Should this event from pad `id` be delivered? Unknown pads count as physical.
    fn accept(&mut self, id: &Id, input: PadInput) -> bool {
        let any_physical = self.any_physical();
        let Some(slot) = self.pads.get_mut(id) else {
            return true;
        };
        let ignored = ignore_virtual_pad(slot.is_virtual, any_physical, self.allow_virtual);
        match input {
            PadInput::Press(b) => {
                if !ignored {
                    slot.latch(Control::Button(b));
                }
                !ignored
            }
            PadInput::Release(b) => slot.unlatch(Control::Button(b)) || !ignored,
            PadInput::Value(b, v) => slot.analog(Control::Analog(b), v, ignored),
            PadInput::Axis(a, v) => slot.analog(Control::Axis(a), v, ignored),
            PadInput::Other => !ignored,
        }
    }
}

/// Classify one connected gilrs pad against a fresh sysfs scan.
fn classify_pad(gilrs: &gilrs::Gilrs, id: gilrs::GamepadId) -> bool {
    let pad = gilrs.gamepad(id);
    let devs = scan_input_devices(std::path::Path::new("/sys/class/input"));
    let virt = pad_is_virtual(pad.os_name(), pad.vendor_id(), pad.product_id(), &devs);
    tracing::info!(
        "gamepad: {id:?} '{}' is {}",
        pad.os_name(),
        if virt { "virtual (uinput)" } else { "physical" }
    );
    virt
}

/// How far a stick must go to count as someone using that pad: the page's own threshold for
/// moving the cursor, so a worn stick on the table cannot claim the hints.
const STICK_USED: f32 = 0.6;

fn style_of(gilrs: &gilrs::Gilrs, id: gilrs::GamepadId) -> PadStyle {
    let pad = gilrs.gamepad(id);
    PadStyle::of(pad.vendor_id(), &format!("{} {}", pad.os_name(), pad.name()))
}

pub fn gamepad_loop(handle: tauri::AppHandle) {
    let mut gilrs = match gilrs::Gilrs::new() {
        Ok(g) => g,
        Err(e) => {
            tracing::error!("gilrs init FAILED: {e}");
            let _ = handle.emit("gamepad-status", format!("gilrs init FAILED: {e}"));
            return;
        }
    };

    let pads: Vec<String> = gilrs
        .gamepads()
        .map(|(id, g)| format!("{id:?}:{}", g.name()))
        .collect();
    tracing::info!("gilrs ready — {} pad(s): {pads:?}", pads.len());
    let _ = handle.emit(
        "gamepad-status",
        format!("gilrs ready — {} pad(s) connected: {pads:?}", pads.len()),
    );

    // Virtual-pad filter (see ignore_virtual_pad): which connected pads are uinput-backed.
    // Re-classified on Connected (sysfs read), dropped on Disconnected — never per event.
    // PadFilter also carries each pad's held controls across an eligibility change.
    let allow_virtual = std::env::var(ALLOW_VIRTUAL_PADS_ENV).is_ok_and(|v| v == "1");
    let mut pad_filter = PadFilter::<gilrs::GamepadId>::new(allow_virtual);
    // Whose button names the on-screen hints use (pad_style.rs).
    let mut pad_styles = PadStyles::<gilrs::GamepadId>::new(allow_virtual);
    for (id, _) in gilrs.gamepads() {
        let is_virtual = classify_pad(&gilrs, id);
        pad_filter.connect(id, is_virtual);
        pad_style::show(&handle, pad_styles.connect(id, style_of(&gilrs, id), is_virtual));
    }

    // Coalesce noisy AxisChanged: a jittery resting stick streams ~125 events/s/axis; the
    // frontend only needs coarse values for its 0.6 deadband. Emit only when an axis has moved
    // at least AXIS_EPS from its last EMITTED value (cuts IPC volume ~10x on drifty sticks).
    let mut last_axis: std::collections::HashMap<(gilrs::GamepadId, gilrs::Axis), f32> =
        std::collections::HashMap::new();
    const AXIS_EPS: f32 = 0.05;

    // Guide/Home: tap toggles Home / the last running app; hold opens the task overview
    // at the threshold, while still pressed. Neither gesture kills an app. Track presses per
    // controller: a release from a second (or virtual) pad must not turn another pad's hold
    // into a tap. One gesture emits only once even when two pads overlap.
    let guide_hold = Duration::from_millis(crate::config::load_or_create().input.guide_hold_ms);
    let mut guide = GuideGesture::<gilrs::GamepadId>::new();

    // Virtual keyboard/mouse bridge: while a launched app is in front, the pad drives IT
    // (arrows/Enter/Esc, pointer on the right stick — see navpad.rs). None when /dev/uinput
    // isn't writable; everything else works without it. Only built where it can ever fire —
    // on a plain desktop the activation gate never passes, so constructing it just left a
    // phantom kernel input device registered for the whole run.
    let mut navpad = if !crate::switcher::session_ok() {
        tracing::info!("navpad: not in a gamescope session — virtual input bridge not created");
        None
    } else if crate::navpad::turned_off() {
        tracing::info!("navpad: OMNIDECK_NAVPAD=0 — virtual input bridge not created");
        None
    } else {
        crate::navpad::NavPad::new()
    };

    // Screensaver idle detection ([screensaver] in config.rs, roadmap Appendix C #1): a
    // single "idle" event after `idle_dim_secs` without user input, "active" on the next
    // input. The frontend owns the staged dim → Ken-Burns → blank presentation (and the
    // `enabled` gate) — the backend only reports the transition.
    //
    // What counts as input: pad events past the AXIS_EPS filter, plus anything reported
    // via `notify_activity` (the webview's own DOM keydown/pointermove — covers desktop-
    // mode keyboard/mouse use, since the webview has focus in exactly that case).
    // KNOWN LIMITATION: keyboard/mouse input that goes to a LAUNCHED app (which holds
    // focus, so neither the pad bridge nor the webview sees it) does not reset the clock —
    // the backend owns no keyboard/mouse device. The frontend overlay (#29) compensates
    // locally: it suppresses/resets on its own input events and while an app session is
    // in front.
    // The threshold is read once at thread start (this thread outlives config edits; a
    // changed idle_dim_secs applies on restart, same as other backend-side config).
    let idle_after =
        std::time::Duration::from_secs(crate::config::load_or_create().screensaver.idle_dim_secs);
    let mut last_input = std::time::Instant::now();
    let mut idle = false;

    // gilrs can miss a controller that comes or goes together with another one (hotplug.rs). It is
    // started anew then: the old one's controllers go, and after that the new one's come.
    use gilrs::LinuxGamepadExt as _;
    let paths = |gilrs: &gilrs::Gilrs| gilrs.gamepads().map(|(id, pad)| (id.into(), pad.devpath().to_path_buf())).collect::<Vec<_>>();
    let mut hotplug = crate::hotplug::Hotplug::new(std::path::Path::new("/sys/class/input"));
    hotplug.started(&paths(&gilrs), Instant::now());
    let mut fresh: Option<gilrs::Gilrs> = None;
    let mut told = std::collections::VecDeque::new();

    loop {
        if hotplug.lost_track(Instant::now()) {
            match gilrs::Gilrs::new() {
                Ok(new) => {
                    tracing::info!("gamepad: a controller that came or went was missed, looking for all of them again");
                    told.extend(gilrs.gamepads().map(|(id, _)| gilrs::Event::new(id, gilrs::EventType::Disconnected)));
                    fresh = Some(new);
                }
                Err(e) => tracing::warn!("gamepad: a controller that came or went was missed: {e}"),
            }
        }
        // Any button/axis event this tick (post-epsilon) counts as screensaver activity.
        let mut saw_input = false;
        while let Some(gilrs::Event { id, event, .. }) = {
            if let Some(new) = fresh.take_if(|_| told.is_empty()) {
                gilrs = new;
                last_axis.clear();
                hotplug.started(&paths(&gilrs), Instant::now());
                told.extend(gilrs.gamepads().map(|(id, _)| gilrs::Event::new(id, gilrs::EventType::Connected)));
            }
            told.pop_front().or_else(|| {
                let told = gilrs.next_event()?;
                match told.event {
                    gilrs::EventType::Connected => hotplug.came(told.id.into(), gilrs.gamepad(told.id).devpath(), Instant::now()),
                    gilrs::EventType::Disconnected => hotplug.went(told.id.into(), Instant::now()),
                    _ => {}
                }
                Some(told)
            })
        } {
            // FIRST, before Guide handling: a duplicated Guide press would toggle twice.
            let deliver = match &event {
                gilrs::EventType::Connected => {
                    let is_virtual = classify_pad(&gilrs, id);
                    pad_filter.connect(id, is_virtual);
                    pad_style::show(&handle, pad_styles.connect(id, style_of(&gilrs, id), is_virtual));
                    pad_filter.accept(&id, PadInput::Other)
                }
                gilrs::EventType::Disconnected => {
                    pad_style::show(&handle, pad_styles.disconnect(id));
                    pad_filter.disconnect(&id)
                }
                ev => pad_filter.accept(&id, PadInput::of(ev)),
            };
            if !deliver {
                continue;
            }
            // Before Guide and the app in front take their share: a pad used there is in use too.
            let in_use = match &event {
                gilrs::EventType::ButtonPressed(..) => true,
                gilrs::EventType::AxisChanged(_, v, _) => v.abs() >= STICK_USED,
                _ => false,
            };
            if in_use {
                pad_style::show(&handle, pad_styles.used(id));
            }
            let name = gilrs.gamepad(id).name().to_string();
            match &event {
                // On a desktop the button belongs to what has the focus, a game or Steam. In the
                // session it is the way Home from everywhere.
                gilrs::EventType::ButtonPressed(gilrs::Button::Mode, _)
                    if !crate::switcher::session_ok() && !crate::switcher::omnideck_in_front() =>
                {
                    saw_input = true;
                    continue;
                }
                gilrs::EventType::ButtonPressed(gilrs::Button::Mode, _) => {
                    crate::keyboard::close(); // it belongs to the app that is about to go
                    guide.press(id, Instant::now());
                    saw_input = true;
                    continue;
                }
                gilrs::EventType::ButtonReleased(gilrs::Button::Mode, _) => {
                    saw_input = true;
                    if guide.release(&id) {
                        tracing::info!("guide: tap — Home / last app");
                        let _ = handle.emit("guide-tap", ());
                    }
                    continue; // Guide is never forwarded to a launched app
                }
                gilrs::EventType::Disconnected => {
                    guide.disconnect(&id); // don't hold forever after Bluetooth drops
                }
                _ => {}
            }
            // Keep axis diagnostics observable even when the navpad consumes the event.
            // The nested-session stick test drives a focused app, so logging only on the
            // dashboard forwarding path would incorrectly report that gilrs never saw it.
            if let gilrs::EventType::AxisChanged(a, v, _) = &event {
                tracing::debug!("axis {a:?} = {v:.2}");
            }
            // App in front → the pad drives the app through the uinput bridge, and the
            // event is CONSUMED. The hidden dashboard's handler has no app-in-front gate,
            // so forwarding the same press also activated tiles / toggled favorites /
            // opened modals behind the app the user was driving. Guide never reaches here.
            if let Some(np) = navpad.as_mut() {
                if np.handle(&event) {
                    continue;
                }
            }
            // Something else is in front — a Steam game (never owned, so the bridge above
            // stays out of it) or any other window gamescope is presenting: the press belongs
            // to that app, not to the hidden dashboard. Couch box, 2026-09-13: every Cross in
            // KH3 also fired the focused tile behind the game (Jellyfin, then Assassin's
            // Creed), and the resulting focus flips wedged Steam Input. Still user activity.
            if !crate::switcher::omnideck_in_front() {
                saw_input = true;
                continue;
            }
            // Drop sub-epsilon axis jitter before it crosses the IPC boundary.
            if let gilrs::EventType::AxisChanged(a, v, _) = &event {
                let key = (id, *a);
                if last_axis.get(&key).is_some_and(|p| (*p - *v).abs() < AXIS_EPS) {
                    continue;
                }
                last_axis.insert(key, *v);
            }
            // Real user input (buttons, above-epsilon axis motion) resets the idle clock;
            // Connected/Disconnected/other are not someone touching the pad.
            if matches!(
                &event,
                gilrs::EventType::ButtonPressed(..)
                    | gilrs::EventType::ButtonReleased(..)
                    | gilrs::EventType::ButtonChanged(..)
                    | gilrs::EventType::AxisChanged(..)
            ) {
                saw_input = true;
            }
            let (kind, code, value) = match event {
                gilrs::EventType::ButtonPressed(b, _) => {
                    ("button_pressed".to_string(), format!("{b:?}"), 1.0)
                }
                gilrs::EventType::ButtonReleased(b, _) => {
                    ("button_released".to_string(), format!("{b:?}"), 0.0)
                }
                gilrs::EventType::ButtonChanged(b, v, _) => {
                    ("button_changed".to_string(), format!("{b:?}"), v)
                }
                gilrs::EventType::AxisChanged(a, v, _) => {
                    ("axis_changed".to_string(), format!("{a:?}"), v)
                }
                gilrs::EventType::Connected => ("connected".to_string(), String::new(), 0.0),
                gilrs::EventType::Disconnected => {
                    ("disconnected".to_string(), String::new(), 0.0)
                }
                _ => ("other".to_string(), String::new(), 0.0),
            };
            let _ = handle.emit(
                "gamepad-event",
                GamepadEvent {
                    kind,
                    code,
                    value,
                    gamepad: format!("{id:?}"),
                    name,
                },
            );
        }
        // Check after draining the queue: a release already queued must win over a hold.
        // Keep the pressed entries until release, so a hold can fire once while held and
        // every subsequent release is a no-op.
        if guide.tick(Instant::now(), guide_hold) {
            tracing::info!("guide: hold — task overview");
            let _ = handle.emit("guide-hold", ());
        }
        // Bridge housekeeping each tick: arrow auto-repeat, right-stick pointer motion,
        // and releasing anything held if the app vanished mid-press.
        crate::keyboard::tick();
        if let Some(np) = navpad.as_mut() {
            np.tick();
        }
        // Screensaver transitions, checked after the drain so a wake-up press already in
        // the queue wins over an idle expiry in the same tick. Non-pad activity (webview
        // keyboard/mouse via notify_activity) counts the same as pad input.
        if EXTERNAL_ACTIVITY.swap(false, Ordering::Relaxed) {
            saw_input = true;
        }
        if saw_input {
            last_input = std::time::Instant::now();
            if idle {
                idle = false;
                tracing::info!("screensaver: input — active");
                let _ = handle.emit("active", ());
            }
        } else if !idle && last_input.elapsed() >= idle_after {
            if crate::mpris::any_playing() {
                // Playback counts as activity (the dim/blank must never trigger mid-movie):
                // restart the countdown so "idle" fires idle_after AFTER playback stops.
                // (MPRIS only — a launched game without a media player is not covered here;
                // the frontend can additionally suppress while an app session is in front.)
                last_input = std::time::Instant::now();
            } else {
                idle = true;
                tracing::info!("screensaver: no pad input for {idle_after:?} — idle");
                let _ = handle.emit("idle", ());
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(8));
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ignore_virtual_pad, is_virtual_sysfs_path, pad_is_virtual, scan_input_devices,
        GuideGesture, InputDev, PadFilter, PadInput,
    };
    use gilrs::{Axis, Button};
    use std::path::Path;
    use std::time::{Duration, Instant};

    #[test]
    fn virtual_sysfs_path_predicate() {
        // Steam Input's pad on a couch box (uinput).
        assert!(is_virtual_sysfs_path(Path::new(
            "/sys/devices/virtual/input/input42/event21"
        )));
        // A real Bluetooth DualSense through BlueZ's userspace HID (uhid).
        assert!(!is_virtual_sysfs_path(Path::new(
            "/sys/devices/virtual/misc/uhid/0005:054C:0CE6.0009/input/input44/event23"
        )));
        // Real pads: USB and Bluetooth DualSense.
        assert!(!is_virtual_sysfs_path(Path::new(
            "/sys/devices/pci0000:00/0000:00:14.0/usb1/1-4/1-4:1.3/0003:054C:0CE6.0007/input/input30/event18"
        )));
        assert!(!is_virtual_sysfs_path(Path::new(
            "/sys/devices/pci0000:00/0000:00:14.0/usb1/1-9/1-9:1.0/bluetooth/hci0/hci0:256/0005:054C:0CE6.000A/input/input35/event19"
        )));
        // An unresolved class link must not count: callers pass the realpath.
        assert!(!is_virtual_sysfs_path(Path::new(
            "/sys/class/input/event21"
        )));
    }

    fn dev(name: &str, vendor: u16, product: u16, is_virtual: bool) -> InputDev {
        InputDev {
            name: name.into(),
            vendor: Some(vendor),
            product: Some(product),
            is_virtual,
        }
    }

    #[test]
    fn pad_matching_resolves_ambiguity_toward_physical() {
        let devs = [
            dev(
                "Sony Interactive Entertainment DualSense Wireless Controller",
                0x054c,
                0x0ce6,
                false,
            ),
            dev("Microsoft X-Box 360 pad 0", 0x045e, 0x028e, true),
        ];
        assert!(pad_is_virtual(
            "Microsoft X-Box 360 pad 0",
            Some(0x045e),
            Some(0x028e),
            &devs
        ));
        assert!(!pad_is_virtual(
            "Sony Interactive Entertainment DualSense Wireless Controller",
            Some(0x054c),
            Some(0x0ce6),
            &devs
        ));
        // Unknown to sysfs -> treated as physical (never filter what we can't identify).
        assert!(!pad_is_virtual("Mystery Pad", None, None, &devs));
        // Same name on a real device and a virtual one -> physical.
        let both = [dev("Pad", 1, 2, true), dev("Pad", 1, 2, false)];
        assert!(!pad_is_virtual("Pad", Some(1), Some(2), &both));
        // Ids disambiguate same-named devices.
        let split = [dev("Pad", 1, 2, true), dev("Pad", 3, 4, false)];
        assert!(pad_is_virtual("Pad", Some(1), Some(2), &split));
        assert!(!pad_is_virtual("Pad", Some(3), Some(4), &split));
    }

    #[test]
    fn ignore_policy() {
        // Steam's duplicate next to the real pad: dropped.
        assert!(ignore_virtual_pad(true, true, false));
        // Only pad is virtual (InputPlumber handheld, harness): kept.
        assert!(!ignore_virtual_pad(true, false, false));
        // Override keeps everything; physical pads are never dropped.
        assert!(!ignore_virtual_pad(true, true, true));
        assert!(!ignore_virtual_pad(false, true, false));
    }

    #[test]
    fn scan_reads_a_fake_sysfs_tree() {
        let root = std::env::temp_dir().join(format!("omnideck-sysfs-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mk =
            |parent: &str, input: &str, event: &str, name: &str, vendor: &str, product: &str| {
                let node = root.join(parent).join(input);
                std::fs::create_dir_all(node.join("id")).unwrap();
                std::fs::create_dir_all(node.join(event)).unwrap();
                std::fs::write(node.join("name"), format!("{name}\n")).unwrap();
                std::fs::write(node.join("id/vendor"), format!("{vendor}\n")).unwrap();
                std::fs::write(node.join("id/product"), format!("{product}\n")).unwrap();
                // eventN/device -> ../ (the inputN node), as in real sysfs.
                std::os::unix::fs::symlink("..", node.join(event).join("device")).unwrap();
                let class = root.join("class/input");
                std::fs::create_dir_all(&class).unwrap();
                std::os::unix::fs::symlink(node.join(event), class.join(event)).unwrap();
            };
        mk(
            "devices/virtual/input",
            "input42",
            "event21",
            "Microsoft X-Box 360 pad 0",
            "045e",
            "028e",
        );
        mk(
            "devices/pci0000:00/usb1/1-4/input",
            "input30",
            "event18",
            "DualSense",
            "054c",
            "0ce6",
        );
        let mut devs = scan_input_devices(&root.join("class/input"));
        devs.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(
            devs,
            vec![
                dev("DualSense", 0x054c, 0x0ce6, false),
                dev("Microsoft X-Box 360 pad 0", 0x045e, 0x028e, true),
            ]
        );
        assert!(pad_is_virtual(
            "Microsoft X-Box 360 pad 0",
            Some(0x045e),
            Some(0x028e),
            &devs
        ));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tap_and_hold_are_exclusive_and_hold_fires_before_release() {
        let start = Instant::now();
        let mut guide = GuideGesture::<u8>::new();
        guide.press(1, start);
        assert!(!guide.tick(start + Duration::from_millis(799), Duration::from_millis(800)));
        assert!(guide.release(&1));
        guide.press(1, start);
        assert!(guide.tick(start + Duration::from_millis(800), Duration::from_millis(800)));
        assert!(!guide.tick(start + Duration::from_secs(2), Duration::from_millis(800)));
        assert!(!guide.release(&1));
    }

    #[test]
    fn overlapping_pads_and_disconnect_never_emit_a_stray_tap() {
        let start = Instant::now();
        let mut guide = GuideGesture::<u8>::new();
        guide.press(1, start);
        guide.press(2, start + Duration::from_millis(100));
        assert!(!guide.release(&2));
        assert!(guide.tick(start + Duration::from_millis(800), Duration::from_millis(800)));
        guide.disconnect(&1);
        assert!(!guide.release(&1));
        guide.press(2, start + Duration::from_secs(1));
        assert!(guide.release(&2));
    }

    // PadFilter: pad 1 is Steam Input's virtual pad, pad 2 the physical pad behind it.
    const VIRT: u8 = 1;
    const PHYS: u8 = 2;

    /// Route one event the way `gamepad_loop` does: filter first, then Guide handling.
    /// Returns (delivered, guide-tap emitted).
    fn route(
        f: &mut PadFilter<u8>,
        g: &mut GuideGesture<u8>,
        id: u8,
        input: PadInput,
        now: Instant,
    ) -> (bool, bool) {
        if !f.accept(&id, input) {
            return (false, false);
        }
        match input {
            PadInput::Press(Button::Mode) => g.press(id, now),
            PadInput::Release(Button::Mode) => return (true, g.release(&id)),
            _ => {}
        }
        (true, false)
    }

    #[test]
    fn virtual_guide_release_survives_a_physical_hotplug() {
        // Review finding on PR #106: virtual-only Guide press, physical pad connects, the
        // virtual release was dropped, so the press stayed down and `guide-hold` fired.
        let hold = Duration::from_millis(800);
        let t0 = Instant::now();
        let mut f = PadFilter::new(false);
        let mut g = GuideGesture::new();
        f.connect(VIRT, true);
        assert_eq!(
            route(&mut f, &mut g, VIRT, PadInput::Press(Button::Mode), t0),
            (true, false)
        );
        f.connect(PHYS, false);
        let at = t0 + Duration::from_millis(200);
        assert_eq!(
            route(&mut f, &mut g, VIRT, PadInput::Release(Button::Mode), at),
            (true, true),
            "the release of an accepted press is delivered and completes the tap"
        );
        assert!(!g.tick(t0 + hold, hold), "no hold after the user let go");
        // From here on the virtual pad is Steam's duplicate: its next Guide press is dropped,
        // so the physical press alone makes one tap.
        let t1 = t0 + Duration::from_secs(2);
        assert_eq!(
            route(&mut f, &mut g, VIRT, PadInput::Press(Button::Mode), t1),
            (false, false)
        );
        assert_eq!(
            route(&mut f, &mut g, PHYS, PadInput::Press(Button::Mode), t1),
            (true, false)
        );
        assert_eq!(
            route(&mut f, &mut g, VIRT, PadInput::Release(Button::Mode), t1),
            (false, false)
        );
        assert_eq!(
            route(&mut f, &mut g, PHYS, PadInput::Release(Button::Mode), t1),
            (true, true)
        );
    }

    #[test]
    fn virtual_guide_held_then_pad_vanishes_cancels_the_hold() {
        // Same transition, but the virtual pad disappears before the release arrives: its
        // Disconnected must still reach Guide handling so the pending press is dropped.
        let hold = Duration::from_millis(800);
        let t0 = Instant::now();
        let mut f = PadFilter::new(false);
        let mut g = GuideGesture::new();
        f.connect(VIRT, true);
        route(&mut f, &mut g, VIRT, PadInput::Press(Button::Mode), t0);
        f.connect(PHYS, false);
        assert!(
            f.disconnect(&VIRT),
            "a pad with a control down delivers its Disconnected"
        );
        g.disconnect(&VIRT);
        assert!(!g.tick(t0 + hold, hold));
    }

    #[test]
    fn every_control_held_across_the_hotplug_gets_its_closing_event() {
        let mut f = PadFilter::new(false);
        f.connect(VIRT, true);
        // Virtual-only: everything is delivered, and these are down at the transition.
        for input in [
            PadInput::Press(Button::DPadUp),
            PadInput::Press(Button::South),
            PadInput::Value(Button::RightTrigger2, 0.7),
            PadInput::Axis(Axis::RightStickX, 0.9),
            PadInput::Axis(Axis::LeftStickY, -0.8),
        ] {
            assert!(f.accept(&VIRT, input), "{input:?}");
        }
        f.connect(PHYS, false);
        // Fresh input from the now-duplicate pad is dropped straight away.
        assert!(!f.accept(&VIRT, PadInput::Press(Button::East)));
        assert!(!f.accept(&VIRT, PadInput::Axis(Axis::LeftStickX, 0.9)));
        // Held controls keep delivering until released or centred...
        assert!(f.accept(&VIRT, PadInput::Axis(Axis::RightStickX, 0.5)));
        assert!(f.accept(&VIRT, PadInput::Axis(Axis::RightStickX, 0.02)));
        assert!(f.accept(&VIRT, PadInput::Release(Button::DPadUp)));
        assert!(f.accept(&VIRT, PadInput::Release(Button::South)));
        assert!(f.accept(&VIRT, PadInput::Value(Button::RightTrigger2, 0.0)));
        assert!(f.accept(&VIRT, PadInput::Axis(Axis::LeftStickY, 0.0)));
        // ...and are dropped like the rest after that.
        assert!(!f.accept(&VIRT, PadInput::Axis(Axis::RightStickX, 0.6)));
        assert!(!f.accept(&VIRT, PadInput::Release(Button::DPadUp)));
        assert!(!f.accept(&VIRT, PadInput::Press(Button::South)));
        assert!(!f.accept(&VIRT, PadInput::Value(Button::RightTrigger2, 0.5)));
        assert!(!f.accept(&VIRT, PadInput::Other));
        // The physical pad is never filtered.
        assert!(f.accept(&PHYS, PadInput::Press(Button::South)));
        assert!(f.accept(&PHYS, PadInput::Axis(Axis::RightStickX, 0.6)));
    }

    #[test]
    fn filter_connect_disconnect_and_override() {
        let mut f = PadFilter::new(false);
        f.connect(PHYS, false);
        f.connect(VIRT, true);
        // A virtual pad appearing next to a physical one is invisible, including its
        // Connected/Disconnected.
        assert!(!f.accept(&VIRT, PadInput::Other));
        assert!(!f.accept(&VIRT, PadInput::Press(Button::South)));
        assert!(!f.disconnect(&VIRT));
        // Once the physical pad leaves, a lone virtual pad drives the UI again.
        f.connect(VIRT, true);
        assert!(f.disconnect(&PHYS));
        assert!(f.accept(&VIRT, PadInput::Press(Button::South)));
        // A reconnect under a reused id starts with nothing held.
        f.connect(PHYS, false);
        f.connect(VIRT, true);
        assert!(!f.accept(&VIRT, PadInput::Release(Button::South)));
        // Unknown ids count as physical.
        assert!(f.accept(&9, PadInput::Press(Button::South)));
        // OMNIDECK_ALLOW_VIRTUAL_PADS=1 keeps every pad.
        let mut all = PadFilter::new(true);
        all.connect(PHYS, false);
        all.connect(VIRT, true);
        assert!(all.accept(&VIRT, PadInput::Press(Button::South)));
        assert!(all.disconnect(&VIRT));
    }
}
