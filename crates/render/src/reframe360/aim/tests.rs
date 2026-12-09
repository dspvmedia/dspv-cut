//! Drag maths for aiming the view: checked against the effect's own `eval` and `view_ray`, so the
//! tests would catch the maths drifting away from the picture. No media.

use filmcraft_time::Tick;

use super::*;
use crate::effects::FxCtx;
use crate::reframe360::{eval, view_ray};
use filmcraft_project::{EffectInstance, ParamValue, find_effect};

const HALF: f64 = 1000.0;

fn cx() -> FxCtx<'static> {
    FxCtx {
        t: Tick::ZERO,
        px_scale: 1.0,
        seconds: 0.0,
        timecode: "",
        clip_name: "",
        project: None,
        env: None,
        frame_rate: 24.0,
        working: filmcraft_color::WorkingSpace::Rec709,
        scene_peak_nits: None,
        seq_size: (0, 0),
    }
}

fn effect(a: Aim) -> EffectInstance {
    let mut e = find_effect(crate::reframe360::ID).expect("reframe_360 is declared").instance();
    for (k, v) in [("pan", a.pan), ("tilt", a.tilt), ("roll", a.roll), ("fov", a.fov)] {
        e.params.get_mut(k).expect("parameter").value = ParamValue::Float(v);
    }
    e
}

/// The sphere direction the effect draws at window point `p`. A 2000 x 1000 picture gives the
/// effect a window with `half` 1000, the same as [`HALF`].
fn world(a: Aim, p: [f64; 2]) -> [f64; 3] {
    let r = eval(&effect(a), &cx(), 2000, 1000);
    assert!(r.active);
    let v = view_ray(&r, p[0] as f32, p[1] as f32);
    let m = r.rot;
    let d = |i: usize| f64::from(m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2]);
    [d(0), d(1), d(2)]
}

fn angle_between(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    dot.clamp(-1.0, 1.0).acos().to_degrees()
}

/// Pixels from the centre for an angle off the axis, straight-line lens.
fn px(fov: f64, deg: f64) -> f64 {
    HALF * deg.to_radians().tan() / (fov / 2.0).to_radians().tan()
}

fn aim(pan: f64, tilt: f64, roll: f64, fov: f64) -> Aim {
    Aim { pan, tilt, roll, fov }
}

#[test]
fn drag_right_lowers_pan_and_drag_down_raises_tilt() {
    let a = aim(0.0, 0.0, 0.0, 90.0);
    let (pan, tilt) = drag_aim(a, [0.0, 0.0], [px(90.0, 10.0), 0.0], HALF);
    assert!((pan + 10.0).abs() < 1e-3, "pan {pan}");
    assert!(tilt.abs() < 1e-3, "tilt {tilt}");
    let (pan, tilt) = drag_aim(a, [0.0, 0.0], [0.0, px(90.0, 10.0)], HALF);
    assert!(pan.abs() < 1e-3, "pan {pan}");
    assert!((tilt - 10.0).abs() < 1e-3, "tilt {tilt}");
}

#[test]
fn the_point_under_from_ends_up_under_to() {
    let points = [[0.0, 0.0], [600.0, 300.0], [-600.0, 300.0], [600.0, -300.0], [-700.0, -400.0], [900.0, 0.0], [0.0, 450.0], [-300.0, -120.0]];
    for fov in [60.0, 90.0, 110.0] {
        for roll in [0.0, 30.0] {
            let start = aim(20.0, 10.0, roll, fov);
            for (i, from) in points.iter().enumerate() {
                let to = points[(i + 3) % points.len()];
                let (pan, tilt) = drag_aim(start, *from, to, HALF);
                let end = Aim { pan, tilt, ..start };
                let err = angle_between(world(start, *from), world(end, to));
                assert!(err < 0.05, "fov {fov} roll {roll} {from:?} -> {to:?}: {err} degrees off");
            }
        }
    }
}

#[test]
fn wide_lens_drag_is_still_close() {
    for fov in [130.0, 150.0] {
        let start = aim(-40.0, -15.0, 0.0, fov);
        let (from, to) = ([700.0, 200.0], [-500.0, -350.0]);
        let (pan, tilt) = drag_aim(start, from, to, HALF);
        let err = angle_between(world(start, from), world(Aim { pan, tilt, ..start }, to));
        assert!(err < 0.05, "fov {fov}: {err}");
    }
}

#[test]
fn pan_is_not_wrapped() {
    let a = aim(175.0, 0.0, 0.0, 90.0);
    let (pan, _) = drag_aim(a, [0.0, 0.0], [-px(90.0, 20.0), 0.0], HALF);
    assert!((pan - 195.0).abs() < 1e-3, "pan {pan}");
    let a = aim(-175.0, 0.0, 0.0, 90.0);
    let (pan, _) = drag_aim(a, [0.0, 0.0], [px(90.0, 20.0), 0.0], HALF);
    assert!((pan + 195.0).abs() < 1e-3, "pan {pan}");
}

#[test]
fn tilt_clamps_at_the_poles() {
    let a = aim(0.0, 80.0, 0.0, 90.0);
    let (_, tilt) = drag_aim(a, [0.0, 0.0], [0.0, px(90.0, 40.0)], HALF);
    assert_eq!(tilt, 90.0);
    let a = aim(0.0, -80.0, 0.0, 90.0);
    let (_, tilt) = drag_aim(a, [0.0, 0.0], [0.0, -px(90.0, 40.0)], HALF);
    assert_eq!(tilt, -90.0);
}

#[test]
fn zero_drag_changes_nothing() {
    let a = aim(33.0, -12.0, 17.0, 90.0);
    for p in [[0.0, 0.0], [500.0, -200.0]] {
        let (pan, tilt) = drag_aim(a, p, p, HALF);
        assert!((pan - 33.0).abs() < 1e-3 && (tilt + 12.0).abs() < 1e-3, "{pan} {tilt}");
    }
}

#[test]
fn bad_input_returns_the_start() {
    let a = aim(33.0, -12.0, 17.0, 90.0);
    let same = (33.0, -12.0);
    assert_eq!(drag_aim(a, [f64::NAN, 0.0], [1.0, 1.0], HALF), same);
    assert_eq!(drag_aim(a, [0.0, 0.0], [f64::INFINITY, 1.0], HALF), same);
    assert_eq!(drag_aim(a, [0.0, 0.0], [1.0, 1.0], 0.0), same);
    assert_eq!(drag_aim(a, [0.0, 0.0], [1.0, 1.0], -5.0), same);
    assert_eq!(drag_aim(a, [0.0, 0.0], [1.0, 1.0], f64::NAN), same);
    assert!(drag_aim(aim(f64::NAN, 0.0, 0.0, 90.0), [0.0, 0.0], [1.0, 1.0], HALF).0.is_nan());
    let (pan, tilt) = drag_aim(aim(0.0, 0.0, 0.0, f64::NAN), [0.0, 0.0], [1.0, 1.0], HALF);
    assert!(pan == 0.0 && tilt == 0.0);
    // a huge drag is still a finite answer
    let (pan, tilt) = drag_aim(a, [0.0, 0.0], [1e300, -1e300], HALF);
    assert!(pan.is_finite() && (-90.0..=90.0).contains(&tilt));
}

#[test]
fn roll_quarter_turn_is_ninety() {
    assert!((drag_roll(0.0, [100.0, 0.0], [0.0, 100.0]) - 90.0).abs() < 1e-9);
    assert!((drag_roll(10.0, [0.0, 100.0], [100.0, 0.0]) - (10.0 - 90.0)).abs() < 1e-9);
    // the short way round across the half-turn
    assert!((drag_roll(0.0, [100.0, 1.0], [-100.0, 1.0]) - 178.85).abs() < 0.1);
    assert!((drag_roll(0.0, [-100.0, -1.0], [-100.0, 1.0]) - (-1.146)).abs() < 0.01);
}

#[test]
fn roll_ignores_a_pointer_on_the_centre_and_bad_numbers() {
    assert_eq!(drag_roll(5.0, [0.0, 0.0], [10.0, 10.0]), 5.0);
    assert_eq!(drag_roll(5.0, [10.0, 10.0], [0.0, 0.0]), 5.0);
    assert_eq!(drag_roll(5.0, [f64::NAN, 1.0], [10.0, 10.0]), 5.0);
    assert_eq!(drag_roll(5.0, [1.0, 1.0], [f64::INFINITY, 10.0]), 5.0);
}

#[test]
fn wheel_fov_zooms_clamps_and_is_monotonic() {
    assert!((wheel_fov(90.0, 1.0) - 90.0 * 0.96).abs() < 1e-9);
    assert!((wheel_fov(90.0, -1.0) - 90.0 / 0.96).abs() < 1e-9);
    assert_eq!(wheel_fov(90.0, 0.0), 90.0);
    assert_eq!(wheel_fov(35.0, 100.0), 30.0);
    assert_eq!(wheel_fov(140.0, -100.0), 150.0);
    let mut last = f64::MAX;
    for n in -20..=20 {
        let f = wheel_fov(90.0, f64::from(n));
        assert!(f <= last, "not monotonic at {n}");
        assert!((30.0..=150.0).contains(&f));
        last = f;
    }
}

#[test]
fn wheel_fov_bad_input_returns_the_start() {
    assert_eq!(wheel_fov(90.0, f64::NAN), 90.0);
    assert_eq!(wheel_fov(90.0, f64::INFINITY), 90.0);
    assert!(wheel_fov(f64::NAN, 1.0).is_nan());
}

#[test]
fn an_unreachable_root_does_not_beat_an_exact_one() {
    // The two tilt roots are 120 and 30. Only 30 is a real view; 120 must not be clamped to 90 and
    // chosen just because it is nearer the start tilt of 80.
    let start = aim(0.0, 80.0, 0.0, 90.0);
    let (from, to) = ([0.0, px(90.0, 35.0)], [0.0, -px(90.0, 15.0)]);
    let (pan, tilt) = drag_aim(start, from, to, HALF);
    assert!((tilt - 30.0).abs() < 0.05, "tilt {tilt}");
    let err = angle_between(world(start, from), world(Aim { pan, tilt, ..start }, to));
    assert!(err < 0.05, "{err} degrees off");
}
