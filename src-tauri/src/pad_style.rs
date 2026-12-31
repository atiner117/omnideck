// OmniDeck — which button names the on-screen hints should use. Follows the pad last actually
// used and tells the webview only when the style changes; the names themselves live in
// src/lib/padHints.ts. This runs in the gamepad thread and not in the webview, because the webview
// never sees the Guide button or anything pressed while an app is in front.
use crate::sync::lock_or_recover;
use serde::Serialize;
use std::sync::Mutex;
use tauri::Emitter;

/// The names printed on a pad's buttons. `Xbox` also covers Valve's pads and unknown ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub enum PadStyle {
    PlayStation,
    Xbox,
    Nintendo,
}

impl PadStyle {
    /// By USB vendor where the maker prints one kind of label, else by name: HORI, PowerA, PDP and
    /// others make pads for every console under one vendor id.
    pub fn of(vendor: Option<u16>, name: &str) -> Self {
        match vendor {
            Some(0x054c) => return Self::PlayStation,
            Some(0x057e) => return Self::Nintendo,
            Some(0x045e | 0x28de) => return Self::Xbox,
            _ => {}
        }
        let name = name.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| name.contains(w));
        // Whole words: "PS360" and "PS2700" are not PlayStation pads.
        let console = |w: &str| matches!(w, "ps2" | "ps3" | "ps4" | "ps5");
        if has(&["playstation", "dualshock", "dualsense", "sixaxis"])
            || name.split(|c: char| !c.is_alphanumeric()).any(console)
        {
            Self::PlayStation
        } else if has(&["nintendo", "switch", "joy-con"]) {
            Self::Nintendo
        } else {
            Self::Xbox
        }
    }
}

struct Pad<Id> {
    id: Id,
    style: PadStyle,
    is_virtual: bool,
}

/// Which connected pad the hints follow. Every method returns the style to show, or None when
/// nothing changes hands.
pub struct PadStyles<Id> {
    allow_virtual: bool,
    /// Most recently used last; pads nobody has touched yet come first.
    pads: Vec<Pad<Id>>,
    /// The pad the hints follow, and whether it has been used (or is only connected).
    current: Option<(Id, bool)>,
}

impl<Id: Copy + PartialEq> PadStyles<Id> {
    pub fn new(allow_virtual: bool) -> Self {
        Self { allow_virtual, pads: Vec::new(), current: None }
    }

    /// The same rule as the event filter: Steam's copy of a real pad does not count.
    fn ignored(&self, id: Id) -> bool {
        let any_physical = self.pads.iter().any(|p| !p.is_virtual);
        self.pads.iter().any(|p| {
            p.id == id && crate::gamepad::ignore_virtual_pad(p.is_virtual, any_physical, self.allow_virtual)
        })
    }

    /// Plugging a pad in shows its names, unless another pad is in use.
    pub fn connect(&mut self, id: Id, style: PadStyle, is_virtual: bool) -> Option<PadStyle> {
        self.pads.retain(|p| p.id != id);
        self.pads.insert(0, Pad { id, style, is_virtual });
        let in_use = self.current.is_some_and(|(cur, used)| used && cur != id && !self.ignored(cur));
        if in_use || self.ignored(id) {
            return None;
        }
        self.current = Some((id, false));
        Some(style)
    }

    /// Someone pressed a button or pushed a stick. Called for every such event, so the usual
    /// case (the same pad as before) is one comparison.
    pub fn used(&mut self, id: Id) -> Option<PadStyle> {
        if self.current == Some((id, true)) || self.ignored(id) {
            return None;
        }
        let at = self.pads.iter().position(|p| p.id == id)?;
        let pad = self.pads.remove(at);
        let style = pad.style;
        self.pads.push(pad);
        self.current = Some((id, true));
        Some(style)
    }

    /// Falls back to the pad used most recently before it. A virtual pad that is left over does
    /// not count until it is used: when a real pad goes to sleep, Steam's copy of it can stay.
    pub fn disconnect(&mut self, id: Id) -> Option<PadStyle> {
        self.pads.retain(|p| p.id != id);
        if self.current.is_none_or(|(cur, _)| cur != id) {
            return None;
        }
        let next = self.pads.iter().rev().find(|p| !p.is_virtual || self.allow_virtual);
        self.current = next.map(|p| (p.id, false));
        next.map(|p| p.style)
    }
}

/// What the webview shows now. None until the first pad.
static SHOWN: Mutex<Option<PadStyle>> = Mutex::new(None);

/// The current style, for a page that starts after the pads were found.
#[tauri::command]
pub fn pad_style() -> Option<PadStyle> {
    *lock_or_recover(&SHOWN, "pad_style")
}

/// Pass on what a `PadStyles` method returned; the webview hears only real changes.
pub fn show(handle: &tauri::AppHandle, style: Option<PadStyle>) {
    let Some(style) = style else { return };
    if lock_or_recover(&SHOWN, "pad_style").replace(style) != Some(style) {
        tracing::info!("gamepad: button hints now {style:?}");
        let _ = handle.emit("pad-style", style);
    }
}

#[cfg(test)]
mod tests {
    use super::PadStyle::{Nintendo, PlayStation, Xbox};
    use super::{PadStyle, PadStyles};

    #[test]
    fn style_by_vendor_then_name() {
        for (vendor, name, want) in [
            (0x054c, "DualSense Wireless Controller", PlayStation),
            (0x054c, "Wireless Controller", PlayStation),
            (0x045e, "Xbox Wireless Controller", Xbox),
            (0x045e, "Microsoft X-Box 360 pad 0", Xbox),
            (0x28de, "Steam Controller", Xbox),
            (0x28de, "Steam Virtual Gamepad", Xbox),
            (0x057e, "Pro Controller", Nintendo),
            // One maker, three consoles.
            (0x0f0d, "Hori Fighting Commander PS3", PlayStation),
            (0x0f0d, "HORI CO.,LTD. HORIPAD S for Nintendo Switch", Nintendo),
            (0x0f0d, "HORI Pad for Xbox", Xbox),
            // Unknown and generic pads.
            (0x2dc8, "8BitDo Ultimate Wireless Controller", Xbox),
            (0x1000, "Akishop Customs PS360", Xbox),
            (0x0000, "", Xbox),
        ] {
            assert_eq!(PadStyle::of(Some(vendor), name), want, "{name}");
        }
        assert_eq!(PadStyle::of(None, "PS5 Controller"), PlayStation);
        assert_eq!(PadStyle::of(None, "Generic USB Joystick"), Xbox);
    }

    #[test]
    fn names_on_the_wire() {
        let wire = |s: PadStyle| serde_json::to_value(s).unwrap();
        assert_eq!([PlayStation, Xbox, Nintendo].map(wire), ["playstation", "xbox", "nintendo"]);
    }

    #[test]
    fn follows_the_pad_in_use_and_switches_live() {
        let mut s = PadStyles::new(false);
        assert_eq!(s.connect(1, PlayStation, false), Some(PlayStation));
        assert_eq!(s.used(1), Some(PlayStation));
        assert_eq!(s.used(1), None, "the same pad again is no news");
        // Another pad only plugged in while the first is in use changes nothing...
        assert_eq!(s.connect(2, Xbox, false), None);
        assert_eq!(s.used(1), None);
        // ...until someone picks it up.
        assert_eq!(s.used(2), Some(Xbox));
        assert_eq!(s.used(1), Some(PlayStation));
    }

    #[test]
    fn a_connect_wins_over_a_pad_nobody_has_touched() {
        let mut s = PadStyles::new(false);
        s.connect(1, Xbox, false);
        assert_eq!(s.connect(2, PlayStation, false), Some(PlayStation));
        assert_eq!(s.used(1), Some(Xbox));
    }

    #[test]
    fn a_disconnect_falls_back_to_the_pad_used_before() {
        let mut s = PadStyles::new(false);
        for (id, style) in [(1, Nintendo), (2, PlayStation), (3, Xbox)] {
            s.connect(id, style, false);
        }
        s.used(2);
        s.used(3);
        assert_eq!(s.disconnect(1), None, "not the one in use");
        assert_eq!(s.disconnect(3), Some(PlayStation));
        assert_eq!(s.disconnect(2), None, "the last pad gone: the hints stay as they are");
        assert_eq!(s.connect(4, Xbox, false), Some(Xbox));
    }

    #[test]
    fn steams_copy_of_a_real_pad_never_counts() {
        let mut s = PadStyles::new(false);
        s.connect(1, PlayStation, false);
        assert_eq!(s.connect(9, Xbox, true), None);
        assert_eq!(s.used(9), None);
        assert_eq!(s.used(1), Some(PlayStation));
        assert_eq!(s.used(9), None);
        // The real pad goes to sleep and the copy stays: nobody has picked up an Xbox pad.
        assert_eq!(s.disconnect(1), None);
        // Used on its own it is the pad (a handheld, or a pad only Steam can read).
        assert_eq!(s.used(9), Some(Xbox));
        // A real pad next to it makes it a copy again, even though it was in use.
        assert_eq!(s.connect(1, PlayStation, false), Some(PlayStation));
        assert_eq!(s.used(9), None);
    }

    #[test]
    fn a_virtual_pad_alone_or_allowed_counts() {
        let mut s = PadStyles::new(false);
        assert_eq!(s.connect(9, Xbox, true), Some(Xbox));
        let mut s = PadStyles::new(true);
        s.connect(1, PlayStation, false);
        s.used(1);
        s.connect(9, Xbox, true);
        assert_eq!(s.used(9), Some(Xbox));
        assert_eq!(s.used(1), Some(PlayStation));
        assert_eq!(s.disconnect(1), Some(Xbox));
    }
}
