// OmniDeck — controllers that gilrs misses.
//
// gilrs (0.11.2) hears of controllers that come and go through an edge-triggered eventfd, and
// handles one change per wake-up. Two changes within the same few milliseconds (two controllers
// that wake up together, Steam removing its virtual ones) are one wake-up: the second stays in
// gilrs's queue until the next change, and from then on gilrs is always one behind. A controller
// that came back is dead, one that left still counts as there.
//
// Nothing in its API makes it look again. So after each change its list is compared with the
// kernel's, and if they still differ half a second later, the caller starts gilrs anew.
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The kernel's own path of an input device by its name in /dev/input ("event7"). The name is used
/// again for the next device, the path has a number that is not.
type Devices = HashMap<String, PathBuf>;

/// udev needs a moment after the kernel, so a difference counts when it is still there after this.
const SETTLED: Duration = Duration::from_millis(500);

const MAX_STARTS: u32 = 2;

pub struct Hotplug {
    /// /sys/class/input
    class: PathBuf,
    /// gilrs's controllers by its number for them, with the device behind each as it was when gilrs
    /// took it. (gilrs itself forgets the path of one that goes.)
    known: HashMap<usize, (String, PathBuf)>,
    /// What looks like a controller and gilrs did not have, when it was last found to have lost track.
    missing: HashSet<PathBuf>,
    /// Those of them that it did not take when it was started anew for them either.
    refused: HashSet<PathBuf>,
    look_at: Option<Instant>,
    /// The last look found a difference.
    differed: bool,
    /// How often gilrs was started since it last told of a change itself.
    starts: u32,
}

impl Hotplug {
    pub fn new(class: &Path) -> Self {
        Self { class: class.into(), known: HashMap::new(), missing: HashSet::new(), refused: HashSet::new(), look_at: None, differed: false, starts: 0 }
    }

    /// gilrs has just started with the controllers at these paths ("/dev/input/event7"). One that it
    /// does not have is not refused yet: it can have come after gilrs made its list and before it
    /// listened. That costs one start more where a device is really refused.
    pub fn started(&mut self, paths: &[(usize, PathBuf)], now: Instant) {
        self.known = paths.iter().map(|(id, path)| (*id, self.device(path))).collect();
        self.starts += 1;
        let (_, pads) = devices(&self.class);
        let refused = |device: &PathBuf| self.missing.contains(device) || self.refused.contains(device);
        self.refused = pads.into_iter().filter(|(name, device)| !self.knows(name) && refused(device)).map(|(_, device)| device).collect();
        self.missing.clear();
        // One that came while gilrs was starting is missed too.
        self.look_at = Some(now + SETTLED);
    }

    /// gilrs says that a controller came.
    pub fn came(&mut self, id: usize, path: &Path, now: Instant) {
        self.known.insert(id, self.device(path));
        self.changed(now);
    }

    /// gilrs says that a controller went.
    pub fn went(&mut self, id: usize, now: Instant) {
        self.known.remove(&id);
        self.changed(now);
    }

    fn changed(&mut self, now: Instant) {
        self.look_at = Some(now + SETTLED);
        self.differed = false;
        self.starts = 0;
    }

    fn knows(&self, name: &str) -> bool {
        self.known.values().any(|(known, _)| known == name)
    }

    /// Its name and the device behind it. Gone already: an empty path is no device, so the next look
    /// finds the difference.
    fn device(&self, path: &Path) -> (String, PathBuf) {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let device = std::fs::canonicalize(self.class.join(&name)).unwrap_or_default();
        (name, device)
    }

    /// Called all the time by the pad thread. True: gilrs has lost track, start it anew.
    pub fn lost_track(&mut self, now: Instant) -> bool {
        if self.look_at.is_none_or(|at| now < at) { return false; }
        // Starting it anew does not help, or /sys cannot be compared with its list.
        if self.starts > MAX_STARTS { self.look_at = None; return false; }
        let (all, pads) = devices(&self.class);
        let missing: HashSet<PathBuf> = pads.into_iter()
            .filter(|(name, device)| !self.knows(name) && !self.refused.contains(device)).map(|(_, device)| device).collect();
        let differs = !missing.is_empty() || self.known.values().any(|(name, device)| all.get(name) != Some(device));
        let lost = differs && self.differed;
        if lost { self.missing = missing; }
        self.look_at = (differs && !lost).then(|| now + SETTLED);
        self.differed = differs && !lost;
        lost
    }
}

/// Every event device, and those of them that look like a controller.
fn devices(class: &Path) -> (Devices, Devices) {
    let (mut all, mut pads) = (Devices::new(), Devices::new());
    for entry in std::fs::read_dir(class).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("event") { continue; }
        let Ok(device) = std::fs::canonicalize(entry.path()) else { continue };
        let can = |what: &str| std::fs::read_to_string(entry.path().join("device/capabilities").join(what)).unwrap_or_default();
        if is_pad(&can("key"), &can("abs")) && !udev(&entry.path()).is_some_and(|told| no_joystick(&told)) {
            pads.insert(name.clone(), device.clone());
        }
        all.insert(name, device);
    }
    (all, pads)
}

/// What udev noted about a device. None: it has not got to it yet, or there is no udev here.
fn udev(device: &Path) -> Option<String> {
    let number = std::fs::read_to_string(device.join("dev")).ok()?;
    std::fs::read_to_string(format!("/run/udev/data/c{}", number.trim())).ok()
}

/// gilrs takes only what udev calls a joystick. The lights of some mainboards have all the buttons
/// and axes there are, and are none.
fn no_joystick(udev: &str) -> bool {
    !udev.lines().any(|line| line == "E:ID_INPUT_JOYSTICK=1")
}

/// A joystick or gamepad button (0x120 to 0x13f), and two axes. That leaves out the touchpad and
/// the motion sensors of a controller. `key`, `abs`: bits in hexadecimal words, the highest first.
fn is_pad(key: &str, abs: &str) -> bool {
    let word = |bits: &str, n: usize| bits.split_whitespace().rev().nth(n).and_then(|w| u64::from_str_radix(w, 16).ok()).unwrap_or(0);
    word(key, 0x120 / 64) >> (0x120 % 64) != 0 && word(abs, 0).count_ones() >= 2
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAD: (&str, &str) = ("7fdb000000000000 0 0 0 0", "3003f"); // as a DualSense says it

    struct Sys(tempdir::Dir);
    mod tempdir {
        pub struct Dir(pub std::path::PathBuf);
        impl Drop for Dir {
            fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
        }
    }

    impl Sys {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("omnideck-hotplug-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("class")).unwrap();
            Self(tempdir::Dir(dir))
        }
        fn class(&self) -> PathBuf { self.0.0.join("class") }
        /// The kernel counts `input` up for every device and uses `event` again.
        fn plug(&self, event: u32, input: u32, (key, abs): (&str, &str)) {
            let parent = self.0.0.join(format!("devices/input{input}"));
            let device = parent.join(format!("event{event}"));
            std::fs::create_dir_all(&device).unwrap();
            std::fs::create_dir_all(parent.join("capabilities")).unwrap();
            std::fs::write(parent.join("capabilities/key"), format!("{key}\n")).unwrap();
            std::fs::write(parent.join("capabilities/abs"), format!("{abs}\n")).unwrap();
            std::os::unix::fs::symlink("..", device.join("device")).unwrap();
            std::os::unix::fs::symlink(&device, self.class().join(format!("event{event}"))).unwrap();
        }
        fn unplug(&self, event: u32) { std::fs::remove_file(self.class().join(format!("event{event}"))).unwrap(); }
    }

    fn dev(event: u32) -> PathBuf { format!("/dev/input/event{event}").into() }

    fn pad(event: u32) -> (usize, PathBuf) { (event as usize, dev(event)) }

    /// Looks for five seconds, as the pad thread does.
    fn lost(h: &mut Hotplug, from: Instant) -> bool {
        (0..625).any(|tick| h.lost_track(from + Duration::from_millis(tick * 8)))
    }

    #[test]
    fn a_controller_is_told_from_the_rest_of_it() {
        assert!(is_pad(PAD.0, PAD.1));
        assert!(is_pad("7cdb000000000000 0 0 0 0", "3003f"), "an Xbox pad");
        assert!(!is_pad("", "3f"), "motion sensors");
        assert!(!is_pad("2420 10000 0 0 0 0", "260800000000003"), "a touchpad");
        assert!(!is_pad("1000000000007 ff9f207ac14057ff febeffdfffefffff fffffffffffffffe", ""), "a keyboard");
        assert!(!is_pad("ffff0000 0 0 0 0", ""), "a mouse");
    }

    #[test]
    fn what_udev_does_not_call_a_joystick_is_none() {
        // The light controller of a mainboard: by its buttons and axes it could be one.
        assert!(is_pad("c000 0 0 40000001000000 1200000000 c00000000000000 100000800000000 40000010cc00 10168000000000 0", "100000301ff"));
        assert!(no_joystick("I:6712083\nE:ID_BUS=usb\nG:seat\nG:uaccess\n"));
        assert!(!no_joystick("I:81\nE:ID_INPUT=1\nE:ID_INPUT_JOYSTICK=1\nE:ID_BUS=bluetooth\n"));
    }

    #[test]
    fn two_that_come_or_go_together_are_noticed() {
        let (sys, t) = (Sys::new("together"), Instant::now());
        let later = |s: u64| t + Duration::from_secs(s);
        sys.plug(5, 50, PAD);
        let mut h = Hotplug::new(&sys.class());
        h.started(&[pad(5)], t);
        assert!(!lost(&mut h, t));
        // Two come, gilrs tells of one.
        sys.plug(6, 51, PAD);
        sys.plug(7, 52, PAD);
        h.came(6, &dev(6), later(10));
        assert!(lost(&mut h, later(10)));
        h.started(&[pad(5), pad(6), pad(7)], later(20));
        assert!(!lost(&mut h, later(20)));
        // Two go, and the one gilrs does not tell of is back under the same name.
        sys.unplug(6);
        sys.unplug(7);
        sys.plug(7, 53, PAD);
        h.went(6, later(30));
        assert!(lost(&mut h, later(30)));
    }

    #[test]
    fn what_gilrs_is_right_about_does_not_start_it_anew() {
        let (sys, t) = (Sys::new("right"), Instant::now());
        let later = |ms: u64| t + Duration::from_millis(ms);
        sys.plug(3, 30, PAD); // one that gilrs refuses, a device it may not open
        sys.plug(5, 50, PAD);
        let mut h = Hotplug::new(&sys.class());
        h.started(&[pad(5)], t);
        assert!(lost(&mut h, t)); // once: it could have come while gilrs was starting
        h.started(&[pad(5)], later(5_000));
        assert!(!lost(&mut h, later(5_000)));
        // Its touchpad and sensors, and another controller of which gilrs hears a moment later.
        sys.plug(6, 51, ("2420 10000 0 0 0 0", "260800000000003"));
        sys.unplug(5);
        h.went(5, later(10_000));
        sys.plug(7, 52, PAD);
        assert!(!(0..100).any(|tick| h.lost_track(later(10_000 + tick * 8))));
        h.came(7, &dev(7), later(10_800));
        assert!(!lost(&mut h, later(10_800)));
    }

    #[test]
    fn one_that_comes_while_gilrs_starts_is_noticed() {
        let (sys, t) = (Sys::new("starting"), Instant::now());
        let later = |s: u64| t + Duration::from_secs(s);
        let mut h = Hotplug::new(&sys.class());
        // gilrs has made its list, and two come before it listens.
        sys.plug(6, 51, PAD);
        sys.plug(7, 52, PAD);
        h.started(&[], t);
        assert!(lost(&mut h, t));
        h.started(&[pad(6), pad(7)], later(10));
        assert!(!lost(&mut h, later(10)));
        // The same while it is started anew for another one.
        sys.plug(8, 53, PAD);
        sys.plug(9, 54, PAD);
        h.came(8, &dev(8), later(20));
        assert!(lost(&mut h, later(20)));
        sys.plug(10, 55, PAD);
        h.started(&[pad(6), pad(7), pad(8), pad(9)], later(30));
        assert!(lost(&mut h, later(30)));
        h.started(&[pad(6), pad(7), pad(8), pad(9), pad(10)], later(40));
        assert!(!lost(&mut h, later(40)));
    }

    #[test]
    fn it_gives_up_where_the_lists_cannot_be_compared() {
        let (sys, t) = (Sys::new("blind"), Instant::now());
        let mut h = Hotplug::new(&sys.class()); // a /sys that does not have gilrs's controller
        let starts = (0..20).filter(|&s| {
            h.started(&[pad(5)], t + Duration::from_secs(s * 10));
            lost(&mut h, t + Duration::from_secs(s * 10))
        });
        assert_eq!(starts.count(), 2);
        h.came(6, &dev(6), t + Duration::from_secs(900)); // a change: worth another try
        assert!(lost(&mut h, t + Duration::from_secs(900)));
    }
}
