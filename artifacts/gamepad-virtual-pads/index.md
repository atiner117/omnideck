---
title: "Ignore Steam Input's virtual pad while a physical pad is connected"
kind: walkthrough
status: draft
created: 2026-10-14
updated: 2026-12-15
thread: claude-code:implementation-lane (fix/gamepad-ignore-virtual-pads)
---

## Problem
Steam Input reads the DualSense and re-emits it as a uinput "Microsoft X-Box 360 pad 0".
gilrs opens both, so OmniDeck saw every Steam-forwarded press twice (r2d2). A doubled Guide
tap is two `guide-tap` events.

## Change (src-tauri/src/gamepad.rs)
- `is_virtual_sysfs_path`: realpath of `/sys/class/input/eventN` contains `/devices/virtual/input/`.
  Not all of `/devices/virtual/`: BlueZ's userspace HID puts real Bluetooth pads under `misc/uhid/`.
- `scan_input_devices`: name + id/vendor + id/product + virtual flag per eventN.
- `pad_is_virtual`: gilrs exposes no device path, so a pad (os_name, vendor, product) is
  virtual only if at least one sysfs device matches and every match is virtual.
- `ignore_virtual_pad`: drop a virtual pad's events only while a physical pad is connected
  and `OMNIDECK_ALLOW_VIRTUAL_PADS` is not `1`. Classification happens on startup and on
  `Connected`, never per event; the check runs before Guide handling.
- `packaging/test-session.sh` sets `OMNIDECK_ALLOW_VIRTUAL_PADS=1` (its pad is uinput).

## Decisions not obvious from the diff
- Not "drop every virtual pad": on handhelds InputPlumber hides the real device and exposes
  only a virtual one; the harness pad is virtual too.
- Ambiguity goes to "physical" so a real pad is never dropped by a name collision.

## Not in this change
The watchdog half of the original report (Steam's install-script reaper read as an exit)
is already fixed in 52de173 on PR #97 / fix/steam-guide-coexistence (`Install=1` rejected,
three consecutive missed polls before an exit), and main has no reaper detector at all
(it lands with PR #96).

## Verify
`cargo test --release gamepad::` (path predicate, matching, policy, fake sysfs tree).
On the couch: Steam running with a DualSense connected, the log shows
`gamepad: GamepadId(n) 'Microsoft X-Box 360 pad 0' is virtual (uinput)` and one Guide tap
opens the deck once.

## Fixup 2026-12-15: held input across the virtual-only to physical transition
Review HOLD (P2, HomeLab `artifacts/batch-recovery/reviews/omnideck-106`): with only Steam's
virtual pad connected, a Guide press was accepted; a physical pad then hot-plugged, the virtual
pad became ignored and its release was dropped. The press stayed down and the hold fired
(`guide-hold` on current main, which opens the overview; the reviewed base closed the app).
The same drop stranded D-pad/stick auto-repeat in the frontend and navpad direction/pointer state.

- `PadFilter` (gamepad.rs) replaces the `pad_virtual` map. Each pad tracks the controls it
  delivered that are still down (buttons, analog buttons, axes off-centre at `AXIS_REST` 0.1,
  under every downstream deadzone). An ignored pad still delivers the closing event of a latched
  control (release, or the axis event that recentres it) and nothing else, so press/release pairs
  stay balanced downstream and a real Guide tap across the transition is still a tap.
- An ignored pad's Disconnected is delivered when it still had controls down, so
  `GuideGesture::disconnect` drops a pending Guide press.
- Chosen over "clear guide state on transition": that fixes Guide only, loses the user's tap,
  and still leaves navpad/frontend held state stuck.
- Hot path: per event, one scan over the pad map plus a contains/retain on a small `Vec`; no
  sysfs or allocation beyond the first latch of a control.

Tests: `virtual_guide_release_survives_a_physical_hotplug` (the review's sequence),
`virtual_guide_held_then_pad_vanishes_cancels_the_hold`,
`every_control_held_across_the_hotplug_gets_its_closing_event`,
`filter_connect_disconnect_and_override`. With the old drop-everything rule restored the first
three fail.

Remaining couch test: hold Guide on the virtual pad (Steam Input, physical pad not yet visible to
OmniDeck), connect the physical pad, release. Expect one tap and no overview.
