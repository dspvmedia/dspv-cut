//! DSPV: aiming a 360 Reframe view by dragging in the Program monitor.
//!
//! While 360 Reframe is the selected effect in Effect Controls (enabled, on a clip under the
//! playhead, with the Selection tool, and the clip's picture is 2:1), a drag on the picture aims the
//! view. The picture follows the pointer: drag right and the scene moves right, so Pan goes down;
//! drag down and Tilt goes up. Option-drag rolls the picture by the angle the pointer sweeps around
//! the middle of the view. Shift holds a drag to one axis, Pan or Tilt, whichever moved more; the
//! held axis is not written, so it gets no keyframe, unless an earlier frame of the drag wrote it.
//!
//! The "view window" is what the effect draws into: a sequence-shaped window, in the clip's own
//! pixels, centred on the clip (see `filmcraft_render::reframe360`). It reaches the screen through
//! the clip's Motion matrix, so a clip whose Motion scale, position or rotation was changed by hand
//! still follows the pointer: the pointer is taken back through that matrix into window pixels
//! before the maths in `filmcraft_render::reframe360::aim` is asked.
//!
//! The values go through `effects.setParam` at the playhead while the drag goes on, so a parameter
//! with keyframes gets a keyframe there and a still one changes for the whole clip. Every frame's
//! values come from where the drag started, never from the frame before. One drag is one undo step.
//! A press during playback stops playback first, then aims the frame that is showing.
//!
//! The plain mouse wheel over the view window changes Field of View, 4 percent a notch (wheel up
//! zooms in), kept to 30..=150. Cmd-wheel, Option-wheel, Shift-wheel and a pinch still zoom the
//! monitor, as does the wheel beside the window. It writes through `effects.setParam` at the
//! playhead like a drag, with its own `merge` key; a run of notches is one undo step, and a notch
//! more than half a second after the last one that changed anything begins a new step. While a drag
//! is live the plain wheel is still taken (the monitor does not zoom under the drag's frozen
//! mapping) but writes nothing. Playback started during a drag ends the drag.
//!
//! Automation ids: `program.reframe.area` (the view window on the screen, while the overlay is
//! active), `program.reframe.readout` (while dragging).

use egui::{Color32, CursorIcon, Pos2, Rect, Sense, Stroke, pos2, vec2};
use filmcraft_geom::{Affine, Vec2};
use filmcraft_project::ClipId;
use filmcraft_render::reframe360::aim::{Aim, drag_aim_near, drag_roll_near, wheel_fov};
use filmcraft_render::reframe360::{self, fill_scale, is_equirect};
use serde_json::{Value, json};

use crate::FilmcraftApp;
use crate::panels::transform_handles::selected_effect;
use crate::state::Tool;

/// The `merge` key of a drag's changes: one undo step, whichever parameters the drag changes.
const MERGE: &str = "programReframe";
/// The `merge` key of the wheel's changes to Field of View.
const MERGE_FOV: &str = "programReframeFov";
/// Notches this far apart (seconds) are not one burst: the later one begins a new undo step.
const BURST_GAP: f64 = 0.5;

/// The overlay for this frame: which effect it edits and where the view window is.
#[derive(Clone, Copy, Debug)]
struct Active {
    /// The clip and the index of the 360 Reframe effect in its effects.
    sel: (ClipId, usize),
    /// Clip pixels → screen (Motion included).
    to_screen: Affine,
    /// The middle of the clip, in clip pixels: the window's centre.
    centre: Vec2,
    /// Half the window's longer side, in clip pixels (what the effect calls `half`).
    half: f64,
    /// The window's corners on the screen (TL, TR, BR, BL of the unrotated window).
    quad: [Pos2; 4],
    /// The smallest rectangle round `quad`.
    rect: Rect,
    /// The view as it is at the playhead.
    aim: Aim,
    /// Whether Pan, Tilt, Roll and Field of View have keyframes.
    animated: [bool; 4],
}

/// What a drag takes hold of, decided when it starts.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    /// Pan and Tilt.
    Aim,
    /// Roll (Option held at the press).
    Roll,
}

#[derive(Clone, Copy, Debug)]
struct Drag {
    sel: (ClipId, usize),
    mode: Mode,
    /// The view when the button went down.
    start: Aim,
    /// Screen → window pixels, as it was at the press (the window does not move while aiming).
    to_window: Affine,
    centre: Vec2,
    half: f64,
    /// Where the button went down, in window pixels.
    from: [f64; 2],
    /// The Pan and Roll the drag worked out on the frame before (the press values at first), before
    /// Shift holds an axis: the next frame takes the turn nearest these, so a drag can carry Pan or
    /// Roll past half a turn from the press.
    near: [f64; 2],
    /// The pointer position of the last frame that wrote values.
    last: Pos2,
    /// Whether Shift was down in that frame.
    shift: bool,
    /// Nothing written yet.
    first: bool,
    /// Whether Pan and Tilt have been written in this drag: an axis is written only once it has moved
    /// (or was written before), so a held axis gets no keyframe.
    wrote: [bool; 2],
    /// The egui frame the overlay last saw this drag on: a drag the overlay did not see for a frame
    /// (the eyedropper took the picture, say) is stale.
    seen: u64,
}

/// Whether `p` is inside the convex quadrilateral `quad`.
fn inside(quad: &[Pos2; 4], p: Pos2) -> bool {
    let sides = quad.iter().zip(quad.iter().cycle().skip(1)).map(|(a, b)| (*b - *a).x * (p - *a).y - (*b - *a).y * (p - *a).x);
    let (mut pos, mut neg) = (false, false);
    for s in sides {
        pos |= s > 0.0;
        neg |= s < 0.0;
    }
    pos != neg
}

/// Frame pixels → screen for the picture `pic` showing a `frame`-sized frame.
fn frame_to_screen(pic: Rect, frame: (u32, u32)) -> Affine {
    let (kx, ky) = (pic.width() as f64 / frame.0.max(1) as f64, pic.height() as f64 / frame.1.max(1) as f64);
    Affine::translate(pic.min.x as f64, pic.min.y as f64).then_apply(&Affine::scale(kx, ky))
}

/// This frame's wheel: scroll in points (lines and pages converted), the pinch factor, and whether
/// Cmd (or Ctrl), Option or Shift was held for any of it.
struct WheelInput {
    delta: egui::Vec2,
    pinch: f32,
    modified: bool,
}

fn wheel_input(ctx: &egui::Context) -> WheelInput {
    ctx.input(|i| {
        let mut w = WheelInput { delta: egui::Vec2::ZERO, pinch: 1.0, modified: false };
        for e in &i.events {
            match e {
                egui::Event::MouseWheel { unit, delta, modifiers, .. } => {
                    let points = match unit {
                        egui::MouseWheelUnit::Point => 1.0,
                        egui::MouseWheelUnit::Line => 40.0,
                        egui::MouseWheelUnit::Page => 400.0,
                    };
                    if delta.x.is_finite() && delta.y.is_finite() {
                        w.delta += *delta * points;
                    }
                    w.modified |= modifiers.command || modifiers.mac_cmd || modifiers.ctrl || modifiers.alt || modifiers.shift;
                }
                egui::Event::Zoom(z) if z.is_finite() && *z > 0.0 => w.pinch *= *z,
                _ => {}
            }
        }
        w
    })
}

/// Takes this frame's wheel away from the monitor's canvas, which zooms with it: called when
/// [`AimFrame::taken_wheel`], before the canvas reads its input, so the wheel is Field of View's
/// alone. Only an unmodified wheel is ever taken ([`aim_frame`]), so nothing else is lost.
pub fn take_wheel(ctx: &egui::Context) {
    ctx.input_mut(|i| {
        i.events.retain(|e| !matches!(e, egui::Event::MouseWheel { .. }));
        i.smooth_scroll_delta = egui::Vec2::ZERO;
    });
}

fn screen_point(m: &Affine, v: Vec2) -> Pos2 {
    let q = m.apply(v);
    pos2(q.x as f32, q.y as f32)
}

/// Where the view window is on the screen and what it edits, while the overlay is active for this
/// frame: 360 Reframe is the selected effect of the clip under the playhead, enabled, with the
/// Selection tool, and the clip's picture is 2:1. `pic` is the Program monitor's picture on the
/// screen and `frame` the sequence's frame size.
fn active(app: &FilmcraftApp, pic: Rect, frame: (u32, u32)) -> Option<Active> {
    if app.ui.tool != Tool::Selection || app.ui.mask_pen.is_some() || app.ui.gfx_edit.is_some() {
        return None;
    }
    let (sel, it, e, _) = selected_effect(app).filter(|s| s.3.id == reframe360::ID)?;
    let seq = app.session.active_sequence()?;
    let project = &app.session.project;
    let size = filmcraft_render::source_size(project, it.item).filter(|s| is_equirect(s.0, s.1))?;
    let mt = it.effect_time_at(app.session.playhead());
    let motion = filmcraft_render::motion_matrix(seq, it, size, filmcraft_render::source_par(project, it.item), mt);
    let to_screen = frame_to_screen(pic, frame).then_apply(&motion);

    // the window the effect draws, in the clip's own pixels: the sequence frame shrunk by the Motion
    // scale that blows it back up (`reframe360::eval`)
    let fill = fill_scale((seq.settings.width, seq.settings.height), size);
    let (win_w, win_h) = (f64::from(seq.settings.width) / fill, f64::from(seq.settings.height) / fill);
    let centre = Vec2::new(f64::from(size.0) / 2.0, f64::from(size.1) / 2.0);
    let corner = |sx: f64, sy: f64| screen_point(&to_screen, Vec2::new(centre.x + sx * win_w / 2.0, centre.y + sy * win_h / 2.0));
    let quad = [corner(-1.0, -1.0), corner(1.0, -1.0), corner(1.0, 1.0), corner(-1.0, 1.0)];
    let half = win_w.max(win_h) / 2.0;
    if !(half.is_finite() && half > 0.0 && quad.iter().all(|p| p.x.is_finite() && p.y.is_finite())) {
        return None;
    }
    let animated = ["pan", "tilt", "roll", "fov"].map(|id| e.param(id).is_some_and(|p| !p.keyframes.is_empty()));
    Some(Active {
        sel,
        to_screen,
        centre,
        half,
        quad,
        rect: Rect::from_points(&quad),
        aim: Aim { pan: e.f64_at("pan", mt), tilt: e.f64_at("tilt", mt), roll: e.f64_at("roll", mt), fov: e.f64_at("fov", mt) },
        animated,
    })
}

/// What the aim overlay decided for this frame, once, for both the monitor's zoom input and the
/// overlay itself: where the view window is (when the overlay is active) and, when a plain wheel
/// turned over that window, how many notches. The monitor zooms with the wheel exactly when
/// `taken_wheel` is true, and the overlay uses the same notches, so the two cannot disagree.
#[derive(Clone, Copy, Debug)]
pub struct AimFrame {
    active: Option<Active>,
    notches: Option<f64>,
}

impl AimFrame {
    /// No overlay this frame (another monitor, or the Program picture is owned by something else).
    pub fn none() -> Self {
        AimFrame { active: None, notches: None }
    }
    /// Whether a plain wheel over the view window is for Field of View, so the monitor leaves it.
    pub fn taken_wheel(&self) -> bool {
        self.notches.is_some()
    }
}

/// Decide the overlay for this frame (see [`monitor_overlay`] for when it is active). A plain wheel
/// is one with no pinch and no Cmd, Option or Shift; over the view window itself (not just its
/// bounding box, and not beyond the monitor) it is Field of View's. While a drag of this selection
/// is live it is taken wherever the pointer is, and the overlay writes nothing for it.
pub fn aim_frame(app: &FilmcraftApp, ui: &egui::Ui, pic: Rect, frame: (u32, u32)) -> AimFrame {
    let active = active(app, pic, frame);
    let notches = active.as_ref().and_then(|a| {
        let live = live_drag(ui, a.sel).is_some();
        let w = wheel_input(ui.ctx());
        if (w.pinch - 1.0).abs() > 1e-4 || w.modified {
            return None;
        }
        let area = a.rect.intersect(ui.clip_rect());
        let over = area.is_finite() && area.is_positive() && ui.rect_contains_pointer(area) && ui.ctx().pointer_hover_pos().is_some_and(|p| inside(&a.quad, p));
        let notches = f64::from(w.delta.y) / 40.0;
        ((over || live) && notches.is_finite() && notches != 0.0).then_some(notches)
    });
    AimFrame { active, notches }
}

/// Whether a notch at `now` begins a new undo step: nothing changed before, or the last change was
/// more than [`BURST_GAP`] ago (or the clock went backwards).
fn begins_burst(last: Option<f64>, now: f64) -> bool {
    last.is_none_or(|t| !(0.0..=BURST_GAP).contains(&(now - t)))
}

/// Turn this frame's wheel into a Field of View change at the playhead.
fn wheel(app: &mut FilmcraftApp, ui: &egui::Ui, a: &Active, notches: Option<f64>) {
    let Some(notches) = notches else {
        return;
    };
    let fov = a.aim.fov;
    if !fov.is_finite() {
        return;
    }
    let to = wheel_fov(fov, notches);
    // at either end a notch changes nothing: no write, no undo step, and the burst clock stays
    if !to.is_finite() || (to - fov).abs() < 1e-9 {
        return;
    }
    let clock = drag_key().with("fov-clock");
    let now = ui.input(|i| i.time);
    let begin = begins_burst(ui.data(|m| m.get_temp::<f64>(clock)), now);
    // straight to the session: `effect_controls::run` renumbers `begin` for writes made while a
    // button is down, which would fold a wheel turned in the middle of a drag into the drag's step
    let params = json!({"clip": a.sel.0.0, "effect": a.sel.1, "param": "fov", "value": to, "merge": MERGE_FOV, "begin": begin});
    match app.session.execute("effects.setParam", params) {
        Ok(_) => {
            ui.data_mut(|m| m.insert_temp(clock, now));
        }
        Err(e) => app.ui.status = e.to_string(),
    }
}

/// The aim overlay on the Program monitor picture `pic`. Returns whether it is active this frame,
/// in which case the monitor leaves out the graphics, mask, motion path and transform overlays.
pub fn monitor_overlay(app: &mut FilmcraftApp, ui: &mut egui::Ui, af: AimFrame) -> bool {
    let Some(a) = af.active else {
        clear(ui);
        return false;
    };
    // the part of the window on the monitor
    let area = a.rect.intersect(ui.clip_rect());
    if !(area.is_finite() && area.is_positive()) {
        clear(ui);
        return true;
    }
    // playback started in the middle of a drag ends it: the playhead would move under every write,
    // and nothing is written for this frame's wheel either
    let ended = app.playback.playing && live_drag(ui, a.sel).is_some();
    if ended {
        clear(ui);
    }
    if !ended && live_drag(ui, a.sel).is_none() {
        wheel(app, ui, &a, af.notches);
    }
    let resp = ui.interact(area, drag_key().with("area"), Sense::click_and_drag());
    keyed(ui.ctx(), resp.id, area, "program.reframe.area", "Aim 360 view");
    let left = egui::PointerButton::Primary;

    // a press on the picture while playing stops playback, so the drag aims the frame that shows
    let press = ui.input(|i| i.pointer.primary_pressed().then(|| i.pointer.interact_pos()).flatten());
    if app.playback.playing && press.is_some_and(|p| area.contains(p) && inside(&a.quad, p)) && ui.rect_contains_pointer(area) {
        app.stop();
    }

    if resp.drag_started_by(left) {
        let p = ui.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos()).unwrap_or(area.center());
        match (a.to_screen.inverse(), inside(&a.quad, p)) {
            (Some(inv), true) => {
                let mode = if ui.input(|i| i.modifiers.alt) { Mode::Roll } else { Mode::Aim };
                let d = Drag {
                    sel: a.sel,
                    mode,
                    start: a.aim,
                    to_window: inv,
                    centre: a.centre,
                    half: a.half,
                    from: window(&inv, a.centre, p),
                    near: [a.aim.pan, a.aim.roll],
                    last: p,
                    shift: false,
                    first: true,
                    wrote: [false; 2],
                    seen: ui.ctx().cumulative_frame_nr(),
                };
                ui.data_mut(|m| m.insert_temp(drag_key(), d));
            }
            _ => clear(ui),
        }
    }
    let drag = live_drag(ui, a.sel).map(|mut d| {
        d.seen = ui.ctx().cumulative_frame_nr();
        ui.data_mut(|m| m.insert_temp(drag_key(), d));
        d
    });
    let mut actions: Vec<(String, Value)> = Vec::new();
    if let Some(mut d) = drag
        && resp.dragged_by(left)
    {
        let cur = resp.interact_pointer_pos().unwrap_or(d.last);
        let shift = ui.input(|i| i.modifiers.shift);
        let (now, moving, near) = values(&d, cur, shift);
        if near != d.near {
            d.near = near;
            ui.data_mut(|m| m.insert_temp(drag_key(), d));
        }
        // (also when only the Shift key changed, with the pointer still)
        if d.first || cur != d.last || shift != d.shift {
            let names: Vec<(&str, f64)> = match d.mode {
                Mode::Aim => {
                    d.wrote = [d.wrote[0] || moving[0], d.wrote[1] || moving[1]];
                    [("pan", now.pan, d.wrote[0]), ("tilt", now.tilt, d.wrote[1])].into_iter().filter(|n| n.2).map(|n| (n.0, n.1)).collect()
                }
                Mode::Roll => vec![("roll", now.roll)],
            };
            for (param, v) in names {
                if v.is_finite() {
                    actions.push((
                        "effects.setParam".into(),
                        json!({"clip": d.sel.0.0, "effect": d.sel.1, "param": param, "value": v, "merge": MERGE, "begin": d.first}),
                    ));
                    // only the first write of the drag begins its undo step
                    d.first = false;
                }
            }
            d.last = cur;
            d.shift = shift;
            ui.data_mut(|m| m.insert_temp(drag_key(), d));
        }
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        readout(ui, &a, &d, now, area, cur);
    } else if resp.hovered() && resp.hover_pos().is_some_and(|p| inside(&a.quad, p)) {
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
    }
    if resp.drag_stopped() {
        clear(ui);
    }
    run(app, ui.ctx(), actions);
    true
}

/// Runs the overlay's `effects.setParam` changes: those made while the button is down share one undo step, which the
/// first change of each press begins, as Effect Controls' drags did (upstream's `effect_controls::run`, kept here since
/// upstream moved its own controls to the craft value editors). Each change keeps the overlay's `merge` key.
fn run(app: &mut FilmcraftApp, ctx: &egui::Context, actions: Vec<(String, Value)>) {
    let (down, press) = ctx.input(|i| (i.pointer.any_down(), i.pointer.press_start_time()));
    let key = drag_key().with("step");
    let begun = ctx.data(|d| d.get_temp::<Option<f64>>(key)).flatten();
    let mut wrote = false;
    for (cmd, mut p) in actions {
        if cmd == "effects.setParam" && down {
            if p.get("merge").is_none() {
                p["merge"] = json!(true);
            }
            // only the first write of a frame begins the step: Pan and Tilt are sent together
            p["begin"] = json!(begun != press && !wrote);
            wrote = true;
        }
        if let Err(e) = app.session.execute(&cmd, p) {
            app.ui.status = e.to_string();
        }
    }
    if down && (wrote || begun.is_some()) {
        ctx.data_mut(|d| d.insert_temp(key, press));
    } else if !down {
        ctx.data_mut(|d| d.remove::<Option<f64>>(key));
    }
}

/// The drag in progress for `sel`, if it is still one: the primary button is down and the overlay
/// saw it on this frame or the one before. A drag left over from an interrupted gesture is dropped.
fn live_drag(ui: &egui::Ui, sel: (ClipId, usize)) -> Option<Drag> {
    let d: Drag = ui.data(|m| m.get_temp(drag_key()))?;
    let fresh = ui.ctx().cumulative_frame_nr().saturating_sub(d.seen) <= 1;
    if d.sel == sel && fresh && ui.input(|i| i.pointer.primary_down()) {
        Some(d)
    } else {
        clear(ui);
        None
    }
}

fn drag_key() -> egui::Id {
    egui::Id::unique("program-reframe-aim")
}

/// Forget a drag in progress.
fn clear(ui: &egui::Ui) {
    ui.data_mut(|m| m.remove::<Drag>(drag_key()));
}

/// A screen position in window pixels: from the window's centre, y down.
fn window(to_window: &Affine, centre: Vec2, p: Pos2) -> [f64; 2] {
    let v = to_window.apply(Vec2::new(f64::from(p.x), f64::from(p.y)));
    [v.x - centre.x, v.y - centre.y]
}

/// The view a drag gives with the pointer at `cur`, and which of Pan and Tilt it moves: every number
/// comes from the press and `cur`. With `shift`, only the axis that moved more from the press value
/// follows (neither, while the pointer has not moved); the other stays at its press value and is not
/// moving. Pan and Roll take the turn nearest `d.near`; the third value is the new `near`.
fn values(d: &Drag, cur: Pos2, shift: bool) -> (Aim, [bool; 2], [f64; 2]) {
    let to = window(&d.to_window, d.centre, cur);
    match d.mode {
        Mode::Roll => {
            let roll = drag_roll_near(d.start.roll, d.from, to, d.near[1]);
            (Aim { roll, ..d.start }, [false; 2], [d.near[0], roll])
        }
        Mode::Aim => {
            let (pan, tilt) = drag_aim_near(d.start, d.from, to, d.half, d.near[0]);
            let near = [pan, d.near[1]];
            let (dp, dt) = ((pan - d.start.pan).abs(), (tilt - d.start.tilt).abs());
            let (pan, tilt, moving) = match shift {
                true if dp == 0.0 && dt == 0.0 => (d.start.pan, d.start.tilt, [false; 2]),
                true if dp >= dt => (pan, d.start.tilt, [true, false]),
                true => (d.start.pan, tilt, [false, true]),
                false => (pan, tilt, [true; 2]),
            };
            (Aim { pan, tilt, ..d.start }, moving, near)
        }
    }
}

/// A small readout beside the pointer while dragging: Pan, Tilt, Roll and Field of View to one
/// decimal, with a key mark on each parameter the drag is keying (one with keyframes that the drag
/// writes).
fn readout(ui: &egui::Ui, a: &Active, d: &Drag, now: Aim, area: Rect, cur: Pos2) {
    const ROW: f32 = 15.0;
    const WIDTH: f32 = 128.0;
    const KEY: f32 = 11.0;
    let writes = match d.mode {
        Mode::Aim => [d.wrote[0], d.wrote[1], false, false],
        Mode::Roll => [false, false, true, false],
    };
    let rows = [("Pan", now.pan), ("Tilt", now.tilt), ("Roll", now.roll), ("Field of View", now.fov)];
    let size = vec2(WIDTH + KEY, ROW * rows.len() as f32 + 6.0);
    // beside the pointer, kept inside the view
    let mut at = cur + vec2(18.0, 18.0);
    if at.x + size.x > area.max.x {
        at.x = cur.x - 18.0 - size.x;
    }
    if at.y + size.y > area.max.y {
        at.y = cur.y - 18.0 - size.y;
    }
    let r = Rect::from_min_size(at, size);
    let readout = ui.interact(r, drag_key().with("readout"), Sense::hover());
    keyed(ui.ctx(), readout.id, r, "program.reframe.readout", "Pan, Tilt, Roll, Field of View");
    let env = craft::ui::runtime::env::Env::of(ui);
    let sx = craft::ui::style::StyleCx::of_env(ui.ctx(), &env);
    let accent = sx.color(sx.tokens.color.accent.solid).egui();
    let painter = ui.painter().with_clip_rect(ui.clip_rect().union(r));
    painter.rect_filled(r, 3.0, Color32::from_black_alpha(190));
    let font = egui::FontId::monospace(11.0);
    for (i, ((name, v), (key, keyed))) in rows.iter().zip(writes.iter().zip(a.animated)).enumerate() {
        let y = r.min.y + 3.0 + ROW * i as f32 + ROW / 2.0;
        if *key && keyed {
            // the key mark: a small diamond
            let c = pos2(r.min.x + 8.0, y);
            painter.add(egui::Shape::convex_polygon(
                vec![c + vec2(0.0, -4.0), c + vec2(4.0, 0.0), c + vec2(0.0, 4.0), c + vec2(-4.0, 0.0)],
                accent,
                Stroke::new(1.0, Color32::WHITE),
            ));
        }
        painter.text(pos2(r.min.x + KEY + 4.0, y), egui::Align2::LEFT_CENTER, name, font.clone(), Color32::from_gray(190));
        painter.text(pos2(r.max.x - 6.0, y), egui::Align2::RIGHT_CENTER, format!("{v:.1}\u{b0}"), font.clone(), Color32::WHITE);
    }
}

/// Gives the widget `id` at `rect` its automation key, name and bounds in the access tree, where `ui.elements` and
/// agents look up an element (upstream moved them from the app's own registry to craft's access tree): the key is the
/// node's author id. egui sets bounds only for a widget that reports its info, so they are set here, in points as egui's.
fn keyed(ctx: &egui::Context, id: egui::Id, rect: Rect, key: &str, label: &str) {
    ctx.accesskit_node_builder(id, |node| {
        node.set_author_id(key);
        node.set_label(label);
        node.set_bounds(egui::accesskit::Rect { x0: rect.min.x.into(), y0: rect.min.y.into(), x1: rect.max.x.into(), y1: rect.max.y.into() });
    });
}
