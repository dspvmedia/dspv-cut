//! DSPV: aiming a 360 Reframe view by dragging in the Program monitor, driven headless through the
//! control channel. While 360 Reframe is the selected effect of the clip under the playhead, a drag
//! on the picture changes Pan and Tilt (the picture follows the pointer), Option-drag changes Roll,
//! Shift holds the drag to one axis, and one drag is one undo step. A parameter with keyframes is
//! keyed at the playhead; one without changes for the whole clip. No media files: the clip is a
//! generated 2:1 colour matte.

use std::sync::mpsc::{Sender, channel};

use egui::PointerButton;
use egui_kittest::Harness;
use filmcraft_engine::Session;
use filmcraft_project::{ClipId, ParamValue};
use filmcraft_render::reframe360::aim::{Aim, drag_aim, drag_roll, wheel_fov};
use filmcraft_time::Tick;
use filmcraft_ui_egui::FilmcraftApp;
use filmcraft_ui_egui::control::ControlRequest;
use serde_json::{Value, json};

/// The area the overlay registers while it is active.
const AREA: &str = "program.reframe.area";
/// The reel sequence, and the 2:1 picture in it.
const SEQ: (f64, f64) = (1080.0, 1920.0);
const PICTURE: (u32, u32) = (1440, 720);

struct Driver {
    harness: Harness<'static, FilmcraftApp>,
    tx: Sender<ControlRequest>,
    clip: u64,
    /// The index of the clip's (first) 360 Reframe effect.
    fx: usize,
}

impl Driver {
    fn new(session: Session) -> Self {
        let (tx, rx) = channel();
        // frames 1/60 s apart, as the other monitor tests
        let harness = Harness::builder()
            .with_size(egui::vec2(1600.0, 980.0))
            .with_step_dt(1.0 / 60.0)
            .with_max_steps(10_000)
            .with_os(egui::os::OperatingSystem::from_target_os())
            .build_eframe(move |cc| {
                filmcraft_ui_egui::framework::install_headless(&cc.egui_ctx);
                FilmcraftApp::new(session, &cc.egui_ctx).with_control(rx)
            });
        let mut d = Driver { harness, tx, clip: 0, fx: 0 };
        d.frames(4);
        d.ok("ui.set", json!({"workspace": "Effects"}));
        d
    }

    /// A reel sequence (1080 x 1920) holding one 4 s clip of a `picture`-pixel generated matte,
    /// selected, with the playhead in its middle. The 360 Reframe effect is on the clip when
    /// `reframe` (through `clip.reframe360`, which needs a 2:1 picture) and the effect is selected.
    fn reel(picture: (u32, u32), reframe: bool) -> Self {
        let mut s = Session::default();
        let made = s.execute("file.newColorMatte", json!({"color": "#3366ff", "width": picture.0, "height": picture.1, "seconds": 4.0})).unwrap();
        let mut d = Driver::new(s);
        d.exec("file.newSequenceFromClip", json!({"items": [made["item"]]}));
        d.exec("sequence.settings", json!({"width": SEQ.0, "height": SEQ.1}));
        let seq = d.exec("sequence.inspect", json!({}));
        let item = &seq["video"][0]["items"][0];
        let (clip, start, dur) = (item["clip"].as_u64().unwrap(), item["start"].as_i64().unwrap(), item["duration"].as_i64().unwrap());
        d.clip = clip;
        d.exec("playhead.set", json!({"time": start + dur / 2}));
        d.exec("timeline.select", json!({"clips": [clip]}));
        if reframe {
            let r = d.exec("clip.reframe360", json!({}));
            d.fx = r["clips"][0]["index"].as_u64().unwrap() as usize;
            d.exec("effects.select", json!({"clip": clip, "effect": d.fx}));
        }
        d.frames(3);
        d
    }

    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            let ctx = self.harness.ctx.clone();
            let mut raw = std::mem::take(self.harness.input_mut());
            eframe::App::raw_input_hook(self.harness.state_mut(), &ctx, &mut raw);
            *self.harness.input_mut() = raw;
            self.harness.step();
        }
    }
    fn call(&mut self, method: &str, params: Value) -> Value {
        let (req, reply) = ControlRequest::new(method, params.clone());
        self.tx.send(req).unwrap();
        for _ in 0..600 {
            self.frames(1);
            if let Ok(v) = reply.try_recv() {
                return v;
            }
        }
        panic!("no reply to {method} {params}");
    }
    fn ok(&mut self, method: &str, params: Value) -> Value {
        let r = self.call(method, params.clone());
        assert_eq!(r["ok"], true, "{method} {params}: {r}");
        r["result"].clone()
    }
    fn exec(&mut self, command: &str, params: Value) -> Value {
        let r = self.ok("engine.execute", json!({"command": command, "params": params}));
        self.frames(2);
        r
    }
    fn find(&mut self, id: &str) -> Option<[f64; 4]> {
        let v = self.ok("ui.elements", json!({"prefix": id}));
        let e = v.as_array().unwrap().iter().find(|e| e["id"] == id)?.clone();
        // a node the access tree keeps without bounds is not on the screen this frame
        if e["rect"].is_null() {
            return None;
        }
        let r: Vec<f64> = e["rect"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
        Some([r[0], r[1], r[2], r[3]])
    }
    fn rect(&mut self, id: &str) -> [f64; 4] {
        self.find(id).unwrap_or_else(|| panic!("no element {id}"))
    }
    fn undo_len(&mut self) -> usize {
        self.exec("history.list", json!({}))["undo"].as_array().unwrap().len()
    }

    /// A parameter of effect `fx` of the clip: its value at the playhead and its keyframes.
    fn param_of(&self, fx: usize, param: &str) -> (f64, Vec<(Tick, f64)>) {
        let app = self.harness.state();
        let it = app.session.active_sequence().unwrap().find_item(ClipId(self.clip)).unwrap().1;
        let mt = it.effect_time_at(app.session.playhead());
        let p = it.effects[fx].param(param).unwrap();
        let num = |v: ParamValue| v.as_f64().unwrap();
        (num(p.value_at(mt)), p.keyframes.iter().map(|k| (k.time, num(k.value.clone()))).collect())
    }
    fn num(&self, param: &str) -> f64 {
        self.param_of(self.fx, param).0
    }
    fn keys(&self, param: &str) -> Vec<(Tick, f64)> {
        self.param_of(self.fx, param).1
    }
    fn set(&mut self, param: &str, value: f64) {
        self.exec("effects.setParam", json!({"clip": self.clip, "effect": self.fx, "param": param, "value": value}));
    }
    fn motion_scale(&self) -> f64 {
        let app = self.harness.state();
        let it = app.session.active_sequence().unwrap().find_item(ClipId(self.clip)).unwrap().1;
        it.effect("motion").unwrap().f64_at("scale", Tick::ZERO)
    }

    /// Screen points per sequence pixel on the Program monitor.
    fn k(&mut self) -> f64 {
        self.rect("program.picture")[2] / SEQ.0
    }
    /// The middle of the Program picture, where the view window sits when Motion is as the command left it.
    fn mid(&mut self) -> (f64, f64) {
        let r = self.rect("program.picture");
        (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0)
    }
    /// Half the view window's longer side, in the clip's own pixels (what the effect calls `half`).
    fn half() -> f64 {
        SEQ.0.max(SEQ.1) / filmcraft_render::reframe360::fill_scale((SEQ.0 as u32, SEQ.1 as u32), PICTURE) / 2.0
    }
    fn aim(&self) -> Aim {
        Aim { pan: self.num("pan"), tilt: self.num("tilt"), roll: self.num("roll"), fov: self.num("fov") }
    }
    /// A drag of the left button from `from` by `by` screen points in six steps, holding `mods`.
    fn drag(&mut self, from: (f64, f64), by: (f64, f64), mods: egui::Modifiers) {
        let at = |t: f64| egui::pos2((from.0 + by.0 * t) as f32, (from.1 + by.1 * t) as f32);
        let press = |pos, pressed| egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: mods };
        let mut events = vec![egui::Event::ModifiersChanged(mods), egui::Event::PointerMoved(at(0.0)), press(at(0.0), true)];
        events.extend((1..=6).map(|k| egui::Event::PointerMoved(at(f64::from(k) / 6.0))));
        events.push(press(at(1.0), false));
        events.push(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
        for e in events {
            self.harness.input_mut().events.push(e);
            self.frames(1);
        }
        self.frames(3);
    }
    fn plain(&mut self, from: (f64, f64), by: (f64, f64)) {
        self.drag(from, by, egui::Modifiers::NONE);
    }
}

fn near(a: f64, b: f64, tolerance: f64) -> bool {
    (a - b).abs() <= tolerance
}

#[test]
fn dragging_right_lowers_pan_by_the_amount_the_maths_predicts_and_shift_holds_the_other_axis() {
    let mut d = Driver::reel(PICTURE, true);
    assert!(d.find(AREA).is_some(), "the area is there while 360 Reframe is the selected effect");
    d.set("pan", 20.0);
    d.set("tilt", 10.0);
    let start = d.aim();
    let (k, s) = (d.k(), d.motion_scale() / 100.0);
    let mid = d.mid();
    // a press a little off the middle, and a drag mostly sideways
    let from = (mid.0 + 30.0, mid.1 + 40.0);
    let by = (100.0, 25.0);
    // screen points → the window's own pixels: the Motion scale and the monitor's scale undone
    let win = |p: (f64, f64)| [(p.0 - mid.0) / (k * s), (p.1 - mid.1) / (k * s)];
    let (pan, tilt) = drag_aim(start, win(from), win((from.0 + by.0, from.1 + by.1)), Driver::half());
    assert!(pan < start.pan, "dragging right lowers Pan: {pan}");

    // plain: both follow
    d.plain(from, by);
    assert!(near(d.num("pan"), pan, 0.5), "pan {} vs {pan}", d.num("pan"));
    assert!(near(d.num("tilt"), tilt, 0.5), "tilt {} vs {tilt}", d.num("tilt"));
    assert_eq!(d.num("roll"), 0.0, "Roll is left alone");
    assert_eq!(d.num("fov"), 90.0, "Field of View is left alone");

    // Shift: the axis that moved more (Pan) follows, Tilt stays where the press found it
    d.set("pan", 20.0);
    d.set("tilt", 10.0);
    d.drag(from, by, egui::Modifiers::SHIFT);
    assert!(near(d.num("pan"), pan, 0.5), "pan under Shift {} vs {pan}", d.num("pan"));
    assert_eq!(d.num("tilt"), 10.0, "Tilt stays under Shift");

    // Shift with a mostly vertical drag: Tilt follows and Pan stays
    d.set("pan", 20.0);
    d.set("tilt", 10.0);
    d.drag(from, (10.0, 90.0), egui::Modifiers::SHIFT);
    assert_eq!(d.num("pan"), 20.0, "Pan stays under Shift on a vertical drag");
    assert!(d.num("tilt") > 10.0, "dragging down looks up: {}", d.num("tilt"));
}

#[test]
fn one_drag_is_one_undo_step_and_undo_restores_both_values() {
    let mut d = Driver::reel(PICTURE, true);
    d.set("pan", 20.0);
    d.set("tilt", 10.0);
    let undo = d.undo_len();
    let mid = d.mid();
    d.plain(mid, (60.0, 50.0));
    assert!(d.num("pan") < 20.0 && d.num("tilt") > 10.0, "the drag moved both: {} {}", d.num("pan"), d.num("tilt"));
    assert_eq!(d.undo_len(), undo + 1, "one undo step per drag");
    d.exec("edit.undo", json!({}));
    assert_eq!((d.num("pan"), d.num("tilt")), (20.0, 10.0), "undo puts both back");
}

#[test]
fn with_pan_animated_a_drag_keys_the_playhead_and_changes_still_parameters_for_the_whole_clip() {
    let mut d = Driver::reel(PICTURE, true);
    let seq = d.exec("sequence.inspect", json!({}));
    let item = &seq["video"][0]["items"][0];
    let (start, dur) = (item["start"].as_i64().unwrap(), item["duration"].as_i64().unwrap());
    for (t, v) in [(start + dur / 4, 10.0), (start + dur * 3 / 4, 30.0)] {
        d.exec("effects.setParam", json!({"clip": d.clip, "effect": d.fx, "param": "pan", "value": v, "time": t, "keyframe": true}));
    }
    let before = d.keys("pan");
    assert_eq!(before.len(), 2);
    assert!(d.keys("tilt").is_empty(), "Tilt is still");
    let mid = d.mid();
    d.plain(mid, (60.0, 50.0));
    let after = d.keys("pan");
    assert_eq!(after.len(), 3, "a keyframe at the playhead: {after:?}");
    assert!(after.contains(&before[0]) && after.contains(&before[1]), "the other keyframes are untouched: {before:?} → {after:?}");
    let at = after.iter().find(|k| !before.contains(k)).unwrap();
    assert!(at.1 < 20.0, "the new key holds the dragged Pan: {at:?}");
    assert!(d.keys("tilt").is_empty(), "Tilt gets no keyframe");
    assert!(d.num("tilt") > 0.0, "Tilt changed for the whole clip: {}", d.num("tilt"));
}

#[test]
fn option_drag_changes_only_roll() {
    let mut d = Driver::reel(PICTURE, true);
    d.set("pan", 20.0);
    d.set("tilt", 10.0);
    let undo = d.undo_len();
    let (k, s) = (d.k(), d.motion_scale() / 100.0);
    let mid = d.mid();
    // from beside the middle, round to above it: a quarter turn anticlockwise on screen
    let from = (mid.0 + 60.0, mid.1);
    let to = (mid.0, mid.1 - 60.0);
    let win = |p: (f64, f64)| [(p.0 - mid.0) / (k * s), (p.1 - mid.1) / (k * s)];
    let want = drag_roll(0.0, win(from), win(to));
    assert!(near(want, -90.0, 1e-6));
    d.drag(from, (to.0 - from.0, to.1 - from.1), egui::Modifiers::ALT);
    // the drag goes by straight steps, so only the end points decide the sweep
    assert!(near(d.num("roll"), want, 1.0), "roll {} vs {want}", d.num("roll"));
    assert_eq!((d.num("pan"), d.num("tilt"), d.num("fov")), (20.0, 10.0, 90.0), "nothing else moves");
    assert_eq!(d.undo_len(), undo + 1);
}

#[test]
fn a_hand_changed_motion_still_follows_the_pointer() {
    let mut d = Driver::reel(PICTURE, true);
    let doubled = d.motion_scale() * 2.0;
    d.exec("effects.setParam", json!({"clip": d.clip, "effect": "motion", "param": "scale", "value": doubled}));
    d.exec("effects.setParam", json!({"clip": d.clip, "effect": "motion", "param": "rotation", "value": 90.0}));
    d.frames(3);
    assert!(d.find(AREA).is_some());
    let (k, s) = (d.k(), d.motion_scale() / 100.0);
    assert!(near(s, doubled / 100.0, 1e-9));
    let mid = d.mid();
    // the picture is turned a quarter clockwise: a drag to the screen's right is a drag up in the
    // window, and 100 screen points are 100 / (k * s) of the window's pixels
    let step = 100.0 / (k * s);
    let (pan, tilt) = drag_aim(d.aim(), [0.0, 0.0], [0.0, -step], Driver::half());
    d.plain(mid, (100.0, 0.0));
    assert!(near(d.num("pan"), pan, 0.5), "pan {} vs {pan}", d.num("pan"));
    assert!(near(d.num("tilt"), tilt, 0.5), "tilt {} vs {tilt}", d.num("tilt"));
    assert!(tilt < -1.0, "up in the window looks down: {tilt}");
}

#[test]
fn pan_goes_on_past_the_seam_and_tilt_stops_at_straight_up_and_down() {
    let mut d = Driver::reel(PICTURE, true);
    d.set("pan", 170.0);
    let mid = d.mid();
    d.plain(mid, (-150.0, 0.0));
    assert!(d.num("pan") > 180.0, "Pan is not wrapped: {}", d.num("pan"));
    d.set("pan", 0.0);
    // far down and far up in a few drags: Tilt never leaves -90..90
    for dy in [200.0, 200.0, 200.0] {
        d.plain(mid, (0.0, dy));
        assert!((-90.0..=90.0).contains(&d.num("tilt")), "tilt {}", d.num("tilt"));
    }
    assert!(d.num("tilt") > 60.0, "dragging down looks up: {}", d.num("tilt"));
}

#[test]
fn the_overlay_is_absent_when_the_effect_is_off_or_not_the_selected_one_or_the_tool_is_not_selection_or_the_clip_is_not_2_to_1() {
    let mut d = Driver::reel(PICTURE, true);
    assert!(d.find(AREA).is_some());

    // Motion selected: no aim area, and a drag leaves Pan alone
    d.exec("effects.select", json!({"clip": d.clip, "effect": "motion"}));
    d.frames(2);
    assert!(d.find(AREA).is_none(), "Motion is the selected effect");
    let mid = d.mid();
    d.plain(mid, (40.0, 0.0));
    assert_eq!(d.num("pan"), 0.0);

    // nothing selected
    d.exec("effects.select", json!({"none": true}));
    d.frames(2);
    assert!(d.find(AREA).is_none());

    // disabled
    d.exec("effects.select", json!({"clip": d.clip, "effect": d.fx}));
    d.exec("effects.toggleEnabled", json!({"clip": d.clip, "index": d.fx}));
    d.frames(2);
    assert!(d.find(AREA).is_none(), "a disabled effect has no overlay");
    d.exec("effects.toggleEnabled", json!({"clip": d.clip, "index": d.fx}));
    d.frames(2);
    assert!(d.find(AREA).is_some());

    // another tool
    d.ok("ui.set", json!({"tool": "razor"}));
    d.frames(2);
    assert!(d.find(AREA).is_none(), "the Razor tool has no aim overlay");
    d.ok("ui.set", json!({"tool": "Selection"}));
    d.frames(2);
    assert!(d.find(AREA).is_some());

    // the playhead outside the clip
    d.exec("playhead.set", json!({"time": 0}));
    d.exec("playhead.set", json!({"time": 254_016_000_000_i64 * 60}));
    d.frames(2);
    assert!(d.find(AREA).is_none(), "the playhead is past the clip");
}

#[test]
fn the_overlay_is_absent_on_a_clip_that_is_not_2_to_1() {
    let mut d = Driver::reel((1440, 1080), false);
    d.exec("effects.apply", json!({"clips": [d.clip], "effect": "reframe_360"}));
    let fx = {
        let app = d.harness.state();
        let it = app.session.active_sequence().unwrap().find_item(ClipId(d.clip)).unwrap().1;
        it.effects.iter().position(|e| e.effect == "reframe_360").unwrap()
    };
    d.exec("effects.select", json!({"clip": d.clip, "effect": fx}));
    d.frames(3);
    assert!(d.find(AREA).is_none(), "a 4:3 picture is not a 360 picture");
    let mid = d.mid();
    d.plain(mid, (60.0, 40.0));
    assert_eq!(d.param_of(fx, "pan").0, 0.0, "a drag on it changes nothing");
}

#[test]
fn a_second_instance_is_edited_when_it_is_the_selected_one() {
    let mut d = Driver::reel(PICTURE, true);
    d.exec("effects.apply", json!({"clips": [d.clip], "effect": "reframe_360"}));
    let second = {
        let app = d.harness.state();
        let it = app.session.active_sequence().unwrap().find_item(ClipId(d.clip)).unwrap().1;
        it.effects.iter().rposition(|e| e.effect == "reframe_360").unwrap()
    };
    assert_ne!(second, d.fx, "two instances");
    d.exec("effects.select", json!({"clip": d.clip, "effect": second}));
    d.frames(3);
    let mid = d.mid();
    d.plain(mid, (60.0, 40.0));
    assert!(d.param_of(second, "pan").0 < -1.0, "the selected instance moved: {}", d.param_of(second, "pan").0);
    assert_eq!(d.param_of(d.fx, "pan").0, 0.0, "the other one did not");
    assert_eq!(d.param_of(d.fx, "tilt").0, 0.0);
}

#[test]
fn a_press_during_playback_stops_it_and_the_drag_aims_the_frame_shown() {
    let mut d = Driver::reel(PICTURE, true);
    d.harness.state_mut().play(1.0);
    d.frames(3);
    assert!(d.harness.state().playback.playing);
    let mid = d.mid();
    d.plain(mid, (60.0, 40.0));
    assert!(!d.harness.state().playback.playing, "the press stopped playback");
    assert!(d.num("pan") < -1.0, "and the drag aimed the clip at the playhead: {}", d.num("pan"));
}

#[test]
fn the_area_covers_the_view_window_and_a_readout_shows_while_dragging() {
    // the area covers the view window: with Motion as the command left it, the whole picture
    let mut d = Driver::reel(PICTURE, true);
    let (area, pic) = (d.rect(AREA), d.rect("program.picture"));
    for (a, p) in area.iter().zip(pic) {
        assert!(near(*a, p, 1.5), "{area:?} vs {pic:?}");
    }
    assert!(d.find("program.reframe.readout").is_none(), "no readout before a drag");
    // press and move, and look while the button is down
    let mid = d.mid();
    let at = |dx: f32| egui::pos2(mid.0 as f32 + dx, mid.1 as f32);
    let press = |pos, pressed| egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() };
    for e in [egui::Event::PointerMoved(at(0.0)), press(at(0.0), true), egui::Event::PointerMoved(at(10.0)), egui::Event::PointerMoved(at(30.0))] {
        d.harness.input_mut().events.push(e);
        d.frames(1);
    }
    d.frames(2);
    assert!(d.find("program.reframe.readout").is_some(), "the readout shows while the button is down");
    d.harness.input_mut().events.push(press(at(30.0), false));
    d.frames(3);
    assert!(d.find("program.reframe.readout").is_none(), "and goes when it is let go");
}

// ---- the wheel changes Field of View while the overlay is on

impl Driver {
    /// One wheel event (`dy` points: 40 is a notch up) at `at`, holding `modifiers` (a control-channel
    /// modifiers object), then two frames.
    fn wheel(&mut self, at: (f64, f64), dy: f64, modifiers: Value) {
        self.ok("ui.scroll", json!({"x": at.0, "y": at.1, "dx": 0.0, "dy": dy, "modifiers": modifiers}));
        self.frames(2);
    }
    fn notches(&mut self, n: usize, up: bool) {
        let at = self.mid();
        for _ in 0..n {
            self.wheel(at, if up { 40.0 } else { -40.0 }, json!({}));
        }
    }
    /// The Program monitor's magnification (`null` for Fit).
    fn zoom(&mut self) -> Value {
        self.ok("ui.inspect", json!({}))["ui"]["program"]["zoom"].clone()
    }
}

#[test]
fn the_wheel_over_the_view_window_changes_fov_and_leaves_the_monitor_zoom_alone() {
    let mut d = Driver::reel(PICTURE, true);
    assert_eq!(d.num("fov"), 90.0);
    let at = d.mid();
    d.wheel(at, 40.0, json!({}));
    assert!(near(d.num("fov"), wheel_fov(90.0, 1.0), 1e-9), "a notch up zooms in: {}", d.num("fov"));
    assert!(d.num("fov") < 90.0);
    assert!(d.zoom().is_null(), "the monitor is still at Fit: {}", d.zoom());
    d.wheel(at, -80.0, json!({}));
    assert!(d.num("fov") > 90.0, "two notches down zoom out past where it began: {}", d.num("fov"));
    assert!(d.zoom().is_null());
    assert_eq!((d.num("pan"), d.num("tilt"), d.num("roll")), (0.0, 0.0, 0.0), "nothing else moves");
}

#[test]
fn forty_notches_in_stop_at_30_and_forty_out_stop_at_150_with_no_error() {
    let mut d = Driver::reel(PICTURE, true);
    d.notches(40, true);
    assert_eq!(d.num("fov"), 30.0, "zooming in stops at 30");
    assert!(d.harness.state().ui.status.is_empty(), "no error: {:?}", d.harness.state().ui.status);
    d.notches(5, true);
    assert_eq!(d.num("fov"), 30.0);
    assert!(d.harness.state().ui.status.is_empty(), "{:?}", d.harness.state().ui.status);
    d.notches(60, false);
    assert_eq!(d.num("fov"), 150.0, "zooming out stops at 150");
    assert!(d.harness.state().ui.status.is_empty(), "no error: {:?}", d.harness.state().ui.status);
    assert!(d.zoom().is_null(), "the monitor never zoomed");
}

#[test]
fn a_burst_of_notches_is_one_undo_step_and_two_bursts_a_second_apart_are_two() {
    let mut d = Driver::reel(PICTURE, true);
    let undo = d.undo_len();
    d.notches(6, true);
    let first = d.num("fov");
    assert!(first < 80.0, "{first}");
    assert_eq!(d.undo_len(), undo + 1, "one burst is one undo step");
    // a second of idle frames (the harness steps 1/60 s a frame), then another burst
    d.frames(70);
    d.notches(6, true);
    assert!(d.num("fov") < first - 5.0, "the second burst went on from the first: {}", d.num("fov"));
    assert_eq!(d.undo_len(), undo + 2, "a second burst is a second step");
    d.exec("edit.undo", json!({}));
    assert!(near(d.num("fov"), first, 1e-9), "undo takes back the second burst only: {}", d.num("fov"));
    d.exec("edit.undo", json!({}));
    assert_eq!(d.num("fov"), 90.0, "and then the first");
}

#[test]
fn a_notch_at_the_end_writes_nothing_and_does_not_join_the_next_burst_to_an_old_step() {
    let mut d = Driver::reel(PICTURE, true);
    d.notches(40, true);
    let undo = d.undo_len();
    d.frames(70);
    // already at 30: more notches in change nothing and add no step
    d.notches(3, true);
    assert_eq!(d.undo_len(), undo, "no step for a notch that changes nothing");
    // a notch out a second later is a step of its own, not part of the first burst
    d.notches(1, false);
    assert!(d.num("fov") > 30.0);
    assert_eq!(d.undo_len(), undo + 1);
}

#[test]
fn with_fov_animated_the_wheel_keys_the_playhead_and_a_still_fov_changes_for_the_whole_clip() {
    let mut d = Driver::reel(PICTURE, true);
    d.notches(2, true);
    assert!(d.keys("fov").is_empty(), "a still Field of View gets no keyframe");
    assert!(d.num("fov") < 90.0);
    let seq = d.exec("sequence.inspect", json!({}));
    let item = &seq["video"][0]["items"][0];
    let (start, dur) = (item["start"].as_i64().unwrap(), item["duration"].as_i64().unwrap());
    for (t, v) in [(start + dur / 4, 60.0), (start + dur * 3 / 4, 100.0)] {
        d.exec("effects.setParam", json!({"clip": d.clip, "effect": d.fx, "param": "fov", "value": v, "time": t, "keyframe": true}));
    }
    let before = d.keys("fov");
    assert_eq!(before.len(), 2);
    d.frames(70);
    d.notches(2, true);
    let after = d.keys("fov");
    assert_eq!(after.len(), 3, "a keyframe at the playhead: {after:?}");
    assert!(after.contains(&before[0]) && after.contains(&before[1]), "the others are untouched");
    assert!(d.harness.state().ui.status.is_empty(), "{:?}", d.harness.state().ui.status);
}

#[test]
fn with_the_overlay_off_the_wheel_zooms_the_monitor() {
    let mut d = Driver::reel(PICTURE, true);
    d.exec("effects.select", json!({"clip": d.clip, "effect": "motion"}));
    d.frames(2);
    assert!(d.find(AREA).is_none());
    let at = d.mid();
    d.wheel(at, 40.0, json!({}));
    assert!(d.zoom().as_f64().is_some(), "the monitor zoomed: {}", d.zoom());
    assert_eq!(d.num("fov"), 90.0, "Field of View is untouched");
}

#[test]
fn cmd_wheel_and_pinch_zoom_the_monitor_with_the_overlay_on() {
    let mut d = Driver::reel(PICTURE, true);
    let at = d.mid();
    d.wheel(at, 40.0, json!({"command": true}));
    assert!(d.zoom().as_f64().is_some(), "Cmd-wheel zoomed the monitor: {}", d.zoom());
    assert_eq!(d.num("fov"), 90.0, "and left Field of View alone");

    let mut d = Driver::reel(PICTURE, true);
    let at = d.mid();
    d.harness.input_mut().events.push(egui::Event::PointerMoved(egui::pos2(at.0 as f32, at.1 as f32)));
    d.frames(1);
    d.harness.input_mut().events.push(egui::Event::Zoom(1.2));
    d.frames(2);
    assert!(d.zoom().as_f64().is_some(), "a pinch zoomed the monitor: {}", d.zoom());
    assert_eq!(d.num("fov"), 90.0);
}

#[test]
fn the_wheel_beside_the_view_window_zooms_the_monitor() {
    let mut d = Driver::reel(PICTURE, true);
    // Motion scale down: the view window is a smaller rectangle in the middle of the picture
    d.exec("effects.setParam", json!({"clip": d.clip, "effect": "motion", "param": "scale", "value": 40.0}));
    d.frames(3);
    let (area, pic) = (d.rect(AREA), d.rect("program.picture"));
    assert!(area[2] < pic[2] * 0.6, "the window is smaller than the picture: {area:?} vs {pic:?}");
    // inside the picture, outside the window
    let outside = (pic[0] + 5.0, pic[1] + 5.0);
    d.wheel(outside, 40.0, json!({}));
    assert!(d.zoom().as_f64().is_some(), "the monitor zoomed: {}", d.zoom());
    assert_eq!(d.num("fov"), 90.0, "Field of View is untouched");
}

#[test]
fn with_the_eyedropper_armed_the_wheel_over_the_view_window_still_zooms_the_monitor() {
    let mut d = Driver::reel(PICTURE, true);
    // the armed eyedropper owns the Program picture: the aim overlay is not drawn, so its wheel is not heard
    d.harness.state_mut().ui.eyedropper = Some(filmcraft_ui_egui::state::Eyedropper { clip: d.clip, effect: d.fx, param: "fov".into(), mask: None });
    d.frames(2);
    let at = d.mid();
    d.wheel(at, 40.0, json!({}));
    assert!(d.zoom().as_f64().is_some(), "the monitor zoomed: {}", d.zoom());
    assert_eq!(d.num("fov"), 90.0, "Field of View is untouched");
}

// ---- getting to the overlay in one step: the command and a double-click select 360 Reframe ----

impl Driver {
    /// The effect selected in Effect Controls: its clip, id and instance.
    fn selected(&self) -> Option<(u64, String, usize)> {
        let s = self.harness.state().session.state.selected_effect.as_ref()?;
        Some((s.clip.0, s.effect.clone(), s.instance))
    }
    /// A double click on the Program picture, `fx` and `fy` of the way across and down it.
    fn double_click_picture(&mut self, fx: f64, fy: f64) {
        let r = self.rect("program.picture");
        let at = egui::pos2((r[0] + r[2] * fx) as f32, (r[1] + r[3] * fy) as f32);
        // the pointer is over the picture for a few frames first, as a hand's would be
        self.harness.input_mut().events.push(egui::Event::PointerMoved(at));
        self.frames(4);
        self.ok("ui.click", json!({"x": at.x, "y": at.y, "count": 2}));
        // half a second on, so that nothing after it is counted as part of the double click
        self.frames(33);
    }
}

#[test]
fn the_command_alone_turns_the_overlay_on() {
    let mut d = Driver::reel(PICTURE, false);
    assert!(d.selected().is_none() && d.find(AREA).is_none(), "nothing selected, no overlay");
    let r = d.exec("clip.reframe360", json!({}));
    d.frames(3);
    assert_eq!(r["selected"], json!({"clip": d.clip, "index": r["clips"][0]["index"]}));
    assert_eq!(d.selected(), Some((d.clip, "reframe_360".into(), 0)));
    assert!(d.find(AREA).is_some(), "the aim area is there with no further action");
}

#[test]
fn double_clicking_a_clip_with_360_reframe_selects_it_not_motion() {
    // a 2:1 clip with the effect on, nothing selected
    let mut d = Driver::reel(PICTURE, true);
    d.exec("effects.select", json!({"none": true}));
    assert!(d.find(AREA).is_none());
    d.double_click_picture(0.5, 0.5);
    assert_eq!(d.selected(), Some((d.clip, "reframe_360".into(), 0)), "360 Reframe, not Motion");
    assert!(d.find(AREA).is_some(), "and the overlay is on");
}

#[test]
fn double_clicking_a_clip_without_360_reframe_still_selects_motion() {
    // the same picture without the effect: Motion, as before, with its box
    let mut n = Driver::reel(PICTURE, false);
    // (the clip sits at the top of the reel frame: its Motion was set before the sequence was resized)
    n.double_click_picture(0.5, 0.2);
    assert_eq!(n.selected(), Some((n.clip, "motion".into(), 0)));
    assert!(n.find(AREA).is_none());
    n.rect("program.transform.anchor");
}

#[test]
fn double_clicking_a_clip_that_is_not_2_to_1_selects_motion() {
    // a picture that is not 2:1 cannot carry the overlay, even with the effect put on by hand
    let mut f = Driver::reel((1920, 1080), false);
    f.exec("effects.apply", json!({"clips": [f.clip], "effect": "reframe_360"}));
    assert_eq!(
        f.harness.state().session.active_sequence().unwrap().find_item(ClipId(f.clip)).unwrap().1.effects.iter().filter(|e| e.effect == "reframe_360").count(),
        1
    );
    f.double_click_picture(0.5, 0.5);
    assert_eq!(f.selected(), Some((f.clip, "motion".into(), 0)));
}

#[test]
fn a_disabled_360_reframe_does_not_attract_the_double_click() {
    let mut d = Driver::reel(PICTURE, true);
    d.exec("effects.toggleEnabled", json!({"clip": d.clip, "index": d.fx}));
    d.exec("effects.select", json!({"none": true}));
    assert!(!d.harness.state().session.active_sequence().unwrap().find_item(ClipId(d.clip)).unwrap().1.effects[d.fx].enabled);
    d.double_click_picture(0.5, 0.5);
    assert_eq!(d.selected(), Some((d.clip, "motion".into(), 0)));
    assert!(d.find(AREA).is_none());
}

#[test]
fn a_double_click_while_aiming_changes_nothing_and_keeps_360_reframe_selected() {
    let mut d = Driver::reel(PICTURE, true);
    d.set("pan", 20.0);
    let (undo, aim) = (d.undo_len(), d.aim());
    d.double_click_picture(0.5, 0.5);
    d.double_click_picture(0.3, 0.6);
    assert_eq!(d.selected(), Some((d.clip, "reframe_360".into(), 0)));
    assert!(d.find(AREA).is_some(), "the overlay stays on");
    assert_eq!(d.undo_len(), undo, "no edit, no undo step");
    assert_eq!(d.aim().pan, aim.pan);
    assert_eq!(d.aim().tilt, aim.tilt);
}

#[test]
fn selecting_motion_in_effect_controls_while_aiming_turns_the_overlay_off_and_brings_the_motion_box_back() {
    let mut d = Driver::reel(PICTURE, true);
    assert!(d.find(AREA).is_some());
    assert!(d.find("program.transform.anchor").is_none(), "no Motion box under the overlay");
    d.ok("ui.click", json!({"id": "effectControls.effect.motion"}));
    d.frames(4);
    assert_eq!(d.selected(), Some((d.clip, "motion".into(), 0)));
    assert!(d.find(AREA).is_none(), "the aim overlay is off");
    d.rect("program.transform.anchor");
}

// ---- fix wave: held axis, wheel and playback during a drag, two selected clips

impl Driver {
    /// Feed `events` one a frame, then let the frames settle.
    fn feed(&mut self, events: Vec<egui::Event>) {
        for e in events {
            self.harness.input_mut().events.push(e);
            self.frames(1);
        }
        self.frames(3);
    }
}

fn left(pos: egui::Pos2, pressed: bool, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers }
}

#[test]
fn shift_drag_sideways_adds_no_keyframe_to_an_animated_tilt() {
    let mut d = Driver::reel(PICTURE, true);
    let seq = d.exec("sequence.inspect", json!({}));
    let item = &seq["video"][0]["items"][0];
    let (start, dur) = (item["start"].as_i64().unwrap(), item["duration"].as_i64().unwrap());
    for (t, v) in [(start + dur / 4, 5.0), (start + dur * 3 / 4, 15.0)] {
        d.exec("effects.setParam", json!({"clip": d.clip, "effect": d.fx, "param": "tilt", "value": v, "time": t, "keyframe": true}));
    }
    assert_eq!(d.keys("tilt").len(), 2);
    let mid = d.mid();
    d.drag(mid, (100.0, 0.0), egui::Modifiers::SHIFT);
    assert!(d.num("pan") < -1.0, "Pan changed: {}", d.num("pan"));
    assert_eq!(d.keys("tilt").len(), 2, "the held axis gets no keyframe: {:?}", d.keys("tilt"));
}

#[test]
fn a_wheel_notch_during_a_drag_changes_nothing_and_the_drag_stays_one_step() {
    let mut d = Driver::reel(PICTURE, true);
    let undo = d.undo_len();
    let mid = d.mid();
    let at = |dx: f32, dy: f32| egui::pos2(mid.0 as f32 + dx, mid.1 as f32 + dy);
    let none = egui::Modifiers::NONE;
    d.feed(vec![
        egui::Event::PointerMoved(at(0.0, 0.0)),
        left(at(0.0, 0.0), true, none),
        egui::Event::PointerMoved(at(10.0, 5.0)),
        egui::Event::PointerMoved(at(30.0, 10.0)),
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            source: egui::MouseWheelSource::Wheel,
            delta: egui::vec2(0.0, 40.0),
            modifiers: none,
            phase: egui::TouchPhase::Move,
        },
        egui::Event::PointerMoved(at(50.0, 15.0)),
        egui::Event::PointerMoved(at(70.0, 20.0)),
        left(at(70.0, 20.0), false, none),
    ]);
    assert!(d.num("pan") < -1.0, "the drag aimed: {}", d.num("pan"));
    assert_eq!(d.num("fov"), 90.0, "the wheel did not change Field of View");
    assert!(d.zoom().is_null(), "the monitor did not zoom: {}", d.zoom());
    assert_eq!(d.undo_len(), undo + 1, "one drag, one undo step");
}

#[test]
fn playback_started_in_the_middle_of_a_drag_ends_the_drag() {
    let mut d = Driver::reel(PICTURE, true);
    let seq = d.exec("sequence.inspect", json!({}));
    let item = &seq["video"][0]["items"][0];
    let (start, dur) = (item["start"].as_i64().unwrap(), item["duration"].as_i64().unwrap());
    for (t, v) in [(start + dur / 4, 10.0), (start + dur * 3 / 4, 30.0)] {
        d.exec("effects.setParam", json!({"clip": d.clip, "effect": d.fx, "param": "pan", "value": v, "time": t, "keyframe": true}));
    }
    let mid = d.mid();
    let at = |dx: f32| egui::pos2(mid.0 as f32 + dx, mid.1 as f32);
    let none = egui::Modifiers::NONE;
    d.feed(vec![egui::Event::PointerMoved(at(0.0)), left(at(0.0), true, none), egui::Event::PointerMoved(at(10.0)), egui::Event::PointerMoved(at(20.0))]);
    let before = d.keys("pan");
    assert_eq!(before.len(), 3, "the drag keyed the playhead: {before:?}");
    // playback turns on in the middle of the drag; the headless clock does not run the transport, so
    // the test moves the playhead a frame at a time as the transport would
    d.harness.state_mut().play(1.0);
    d.frames(2);
    assert!(d.harness.state().playback.playing);
    let head = d.harness.state().session.playhead();
    for k in 3..12u32 {
        let step = Tick::from_seconds_f64(0.05 * f64::from(k));
        d.harness.state_mut().session.set_playhead(head + step);
        d.feed(vec![egui::Event::PointerMoved(at(10.0 * k as f32))]);
    }
    assert_eq!(d.keys("pan").len(), 3, "no keyframes after playback started: {:?}", d.keys("pan"));
}

#[test]
fn with_two_clips_selected_a_drag_edits_only_the_selected_instance_clip() {
    let mut d = Driver::reel(PICTURE, true);
    let first = d.clip;
    let head = d.harness.state().session.playhead();
    // a second 2:1 clip on V2 under the playhead, with its own 360 Reframe
    let made = d.ok("engine.execute", json!({"command": "file.newColorMatte", "params": {"color": "#ff3366", "width": 1440, "height": 720, "seconds": 4.0}}));
    d.exec("sequence.addTracks", json!({"video": 1, "audio": 0}));
    d.exec("timeline.setTargeting", json!({"track": "V2", "sourcePatch": true}));
    d.exec("source.open", json!({"item": made["item"]}));
    d.exec("source.overwrite", json!({}));
    let seq = d.exec("sequence.inspect", json!({}));
    let second = seq["video"][1]["items"][0]["clip"].as_u64().unwrap();
    d.harness.state_mut().session.set_playhead(head);
    d.exec("timeline.select", json!({"clips": [second]}));
    let r = d.exec("clip.reframe360", json!({}));
    let second_fx = r["clips"][0]["index"].as_u64().unwrap() as usize;
    d.exec("timeline.select", json!({"clips": [first, second]}));
    d.exec("effects.select", json!({"clip": first, "effect": d.fx}));
    d.frames(3);
    let pan_of = |d: &Driver, clip: u64, fx: usize| {
        let app = d.harness.state();
        let it = app.session.active_sequence().unwrap().find_item(ClipId(clip)).unwrap().1;
        it.effects[fx].f64_at("pan", it.effect_time_at(app.session.playhead()))
    };
    assert!(d.find(AREA).is_some(), "the overlay is on for the selected instance");
    let mid = d.mid();
    d.plain(mid, (60.0, 40.0));
    assert!(pan_of(&d, first, d.fx) < -1.0, "the selected instance moved: {}", pan_of(&d, first, d.fx));
    assert_eq!(pan_of(&d, second, second_fx), 0.0, "the other clip's Pan is left alone");
}

#[test]
fn a_drag_cut_short_by_the_eyedropper_does_not_lock_the_wheel_afterwards() {
    let mut d = Driver::reel(PICTURE, true);
    let mid = d.mid();
    let at = |dx: f32| egui::pos2(mid.0 as f32 + dx, mid.1 as f32);
    let none = egui::Modifiers::NONE;
    d.feed(vec![egui::Event::PointerMoved(at(0.0)), left(at(0.0), true, none), egui::Event::PointerMoved(at(10.0)), egui::Event::PointerMoved(at(30.0))]);
    // the eyedropper takes the picture mid-drag; the button is let go while it is armed
    d.harness.state_mut().ui.eyedropper = Some(filmcraft_ui_egui::state::Eyedropper { clip: d.clip, effect: d.fx, param: "fov".into(), mask: None });
    d.frames(2);
    d.feed(vec![left(at(30.0), false, none)]);
    d.harness.state_mut().ui.eyedropper = None;
    d.frames(3);
    let pan = d.num("pan");
    let undo = d.undo_len();
    d.wheel(mid, 40.0, json!({}));
    assert!(d.num("fov") < 90.0, "the wheel changes Field of View again: {}", d.num("fov"));
    assert!(d.zoom().is_null(), "the monitor did not zoom");
    assert_eq!(d.undo_len(), undo + 1, "one undo step");
    // and a fresh drag works
    d.plain(mid, (60.0, 0.0));
    assert!(d.num("pan") < pan - 1.0, "a new drag aims: {} vs {pan}", d.num("pan"));
}

#[test]
fn a_wheel_notch_in_the_frame_playback_ends_a_drag_writes_nothing() {
    let mut d = Driver::reel(PICTURE, true);
    let mid = d.mid();
    let at = |dx: f32| egui::pos2(mid.0 as f32 + dx, mid.1 as f32);
    let none = egui::Modifiers::NONE;
    d.feed(vec![egui::Event::PointerMoved(at(0.0)), left(at(0.0), true, none), egui::Event::PointerMoved(at(10.0)), egui::Event::PointerMoved(at(30.0))]);
    // playback turns on and a notch arrives in the same frame
    d.harness.state_mut().playback.playing = true;
    d.feed(vec![egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        source: egui::MouseWheelSource::Wheel,
        delta: egui::vec2(0.0, 40.0),
        modifiers: none,
        phase: egui::TouchPhase::Move,
    }]);
    assert_eq!(d.num("fov"), 90.0, "no Field of View write in the frame the drag ended");
}

#[test]
fn an_option_drag_round_the_middle_carries_roll_past_half_a_turn() {
    let mut d = Driver::reel(PICTURE, true);
    let undo = d.undo_len();
    let mid = d.mid();
    // one and a quarter turns clockwise on screen, 30 degrees a frame, 40 points from the middle
    let at = |deg: f64| egui::pos2((mid.0 + 40.0 * deg.to_radians().cos()) as f32, (mid.1 + 40.0 * deg.to_radians().sin()) as f32);
    let alt = egui::Modifiers::ALT;
    let mut events = vec![egui::Event::ModifiersChanged(alt), egui::Event::PointerMoved(at(0.0)), left(at(0.0), true, alt)];
    events.extend((1..=15).map(|k| egui::Event::PointerMoved(at(f64::from(k) * 30.0))));
    events.push(left(at(450.0), false, alt));
    events.push(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
    d.feed(events);
    assert!(near(d.num("roll"), 450.0, 2.0), "roll {}", d.num("roll"));
    assert_eq!((d.num("pan"), d.num("tilt"), d.num("fov")), (0.0, 0.0, 90.0), "nothing else moves");
    assert_eq!(d.undo_len(), undo + 1, "one drag, one undo step");
}
