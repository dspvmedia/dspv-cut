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
use filmcraft_render::reframe360::aim::{Aim, drag_aim, drag_roll};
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
        let app = FilmcraftApp::new(session).with_control(rx);
        // frames 1/60 s apart, as the other monitor tests
        let harness = Harness::builder().with_size(egui::vec2(1600.0, 980.0)).with_step_dt(1.0 / 60.0).with_max_steps(10_000).build_eframe(move |_cc| app);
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
