//! 360 Reframe: the maths, the framing against the sequence, and hostile values. Generated pictures only.

use std::f32::consts::{PI, TAU};

use filmcraft_geom::{Affine, Vec2};
use filmcraft_project::{EffectInstance, ParamValue, find_effect};
use filmcraft_time::Tick;

use super::*;

fn cx(px_scale: f32, seq_size: (u32, u32)) -> FxCtx<'static> {
    FxCtx {
        t: Tick::ZERO,
        px_scale,
        mask_scale: px_scale,
        seconds: 0.0,
        timecode: "",
        clip_name: "",
        project: None,
        env: None,
        frame_rate: 24.0,
        working: filmcraft_color::WorkingSpace::Rec709,
        scene_peak_nits: None,
        seq_size,
    }
}

fn effect(pan: f64, tilt: f64, roll: f64, fov: f64) -> EffectInstance {
    let mut e = find_effect(ID).expect("reframe_360 is declared").instance();
    for (k, v) in [("pan", pan), ("tilt", tilt), ("roll", roll), ("fov", fov)] {
        e.params.get_mut(k).expect("parameter").value = ParamValue::Float(v);
    }
    e
}

/// Red is the picture's longitude as a fraction (0.5 in the middle), green its latitude as a
/// fraction (0.5 on the horizon, smaller above). Linear in the pixel position, so it is cheap to
/// build at any size and bilinear sampling of it is exact.
fn lonlat_picture(w: usize, h: usize) -> Image {
    let mut img = Image::new(w, h);
    for (y, row) in img.px.chunks_mut(w * 4).enumerate() {
        for (x, p) in row.chunks_mut(4).enumerate() {
            p.copy_from_slice(&[(x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32, 0.0, 1.0]);
        }
    }
    img
}

fn px(img: &Image, x: usize, y: usize) -> [f32; 4] {
    img.get(x, y)
}

fn reframed(img: &Image, e: &EffectInstance, c: &FxCtx) -> Image {
    let mut o = img.clone();
    apply(&mut o, &eval(e, c, img.w, img.h));
    o
}

fn near(a: f32, b: f32, tol: f32, what: &str) {
    assert!((a - b).abs() <= tol, "{what}: {a} is not within {tol} of {b}");
}

#[test]
fn the_centre_looks_at_the_middle_of_the_picture() {
    let pic = lonlat_picture(720, 360);
    let o = reframed(&pic, &effect(0.0, 0.0, 0.0, 90.0), &cx(1.0, (0, 0)));
    let c = px(&o, 360, 180);
    near(c[0], 0.5, 2e-3, "longitude at the centre");
    near(c[1], 0.5, 2e-3, "latitude at the centre");
    assert_eq!(c[3], 1.0);
}

#[test]
fn pan_90_shows_what_lay_a_quarter_turn_right() {
    let pic = lonlat_picture(720, 360);
    let o = reframed(&pic, &effect(90.0, 0.0, 0.0, 90.0), &cx(1.0, (0, 0)));
    let c = px(&o, 360, 180);
    near(c[0], 0.75, 2e-3, "longitude a quarter turn right of the middle");
    near(c[1], 0.5, 2e-3, "latitude");
}

#[test]
fn tilt_up_and_roll_clockwise_have_the_stated_signs() {
    let pic = lonlat_picture(720, 360);
    let c = cx(1.0, (0, 0));
    // tilt 30 looks 30 degrees above the horizon: smaller green, 0.5 - 30/180
    let up = reframed(&pic, &effect(0.0, 30.0, 0.0, 90.0), &c);
    near(px(&up, 360, 180)[1], 0.5 - 30.0 / 180.0, 2e-3, "tilt 30 looks up");
    let down = reframed(&pic, &effect(0.0, -30.0, 0.0, 90.0), &c);
    near(px(&down, 360, 180)[1], 0.5 + 30.0 / 180.0, 2e-3, "tilt -30 looks down");

    // roll 90 turns the picture clockwise: what lay above the centre now sits at the right, and
    // what lay to the left now sits at the top
    let rolled = reframed(&pic, &effect(0.0, 0.0, 90.0, 90.0), &c);
    // 100 px right of the centre: rho = 100 / 360, so the ray is atan(rho) from the axis
    let angle = (100.0f32 / 360.0).atan().to_degrees();
    let right = px(&rolled, 460, 180);
    near(right[1], 0.5 - angle / 180.0, 3e-3, "the right edge shows what lay above");
    near(right[0], 0.5, 3e-3, "and nothing sideways");
    let left = px(&rolled, 260, 180);
    near(left[1], 0.5 + angle / 180.0, 3e-3, "the left edge shows what lay below");
    let top = px(&rolled, 360, 80);
    near(top[0], 0.5 - angle / 360.0, 3e-3, "the top shows what lay to the left");
    let bottom = px(&rolled, 360, 280);
    near(bottom[0], 0.5 + angle / 360.0, 3e-3, "the bottom shows what lay to the right");
}

#[test]
fn pan_370_draws_the_same_as_pan_10() {
    let pic = lonlat_picture(360, 180);
    let c = cx(1.0, (0, 0));
    let a = eval(&effect(370.0, 0.0, 0.0, 90.0), &c, 360, 180);
    let b = eval(&effect(10.0, 0.0, 0.0, 90.0), &c, 360, 180);
    assert_eq!(a, b, "the same view");
    assert!(reframed(&pic, &effect(370.0, 0.0, 0.0, 90.0), &c) == reframed(&pic, &effect(10.0, 0.0, 0.0, 90.0), &c), "the same picture, bit for bit");
    assert!(reframed(&pic, &effect(10.0, 0.0, 0.0, 90.0), &c) != reframed(&pic, &effect(0.0, 0.0, 0.0, 90.0), &c), "and it is not the unpanned view");
    // negative turns reach the same views too
    assert_eq!(eval(&effect(-350.0, 0.0, 0.0, 90.0), &c, 360, 180), b);
}

fn turn(r: [[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|i| r[i][0] * v[0] + r[i][1] * v[1] + r[i][2] * v[2])
}

#[test]
fn pan_and_tilt_combine_in_the_stated_order() {
    // R = Ry(pan) * Rx(tilt) * Rz(roll) turns a ray by roll first, then tilt, then pan.
    // Worked by hand for pan 90, tilt 45 on the view axis (0, 0, 1):
    //   tilt 45 looks up:        (0, sin 45, cos 45) = (0, 0.7071, 0.7071)
    //   pan 90 turns that right: (0.7071, 0.7071, 0)  -> longitude 90, latitude 45
    // (pan first and tilt after would give longitude 90, latitude 0.)
    let r = rotation(90.0, 45.0, 0.0);
    let d = turn(r, [0.0, 0.0, 1.0]);
    let h = std::f32::consts::FRAC_1_SQRT_2;
    for (got, want) in d.into_iter().zip([h, h, 0.0]) {
        near(got, want, 1e-6, "pan 90 after tilt 45");
    }
    // and through the whole effect: red 0.5 + 90/360, green 0.5 - 45/180
    let o = reframed(&lonlat_picture(720, 360), &effect(90.0, 45.0, 0.0, 90.0), &cx(1.0, (0, 0)));
    let c = px(&o, 360, 180);
    near(c[0], 0.75, 3e-3, "longitude 90");
    near(c[1], 0.25, 3e-3, "latitude 45");
}

#[test]
fn tilt_and_roll_combine_in_the_stated_order() {
    // Worked by hand for tilt 45, roll 90 on the ray (1, 0, 0) (a ray off to the right):
    //   roll 90 turns it clockwise, the right becomes up:  (0, 1, 0)
    //   tilt 45 about the x axis, looking up:              (0, cos 45, -sin 45) = (0, 0.7071, -0.7071)
    // (tilt first and roll after would give (0, 1, 0).)
    let r = rotation(0.0, 45.0, 90.0);
    let d = turn(r, [1.0, 0.0, 0.0]);
    let h = std::f32::consts::FRAC_1_SQRT_2;
    for (got, want) in d.into_iter().zip([0.0, h, -h]) {
        near(got, want, 1e-6, "tilt 45 after roll 90");
    }
    // all three: pan 90 then turns (0, 0.7071, -0.7071) to (-0.7071, 0.7071, 0)
    let d = turn(rotation(90.0, 45.0, 90.0), [1.0, 0.0, 0.0]);
    for (got, want) in d.into_iter().zip([-h, h, 0.0]) {
        near(got, want, 1e-6, "pan 90 after tilt 45 after roll 90");
    }
}

/// A flat wall one unit in front of the viewer, seen all round: red is the wall's x, green its y
/// (both measured as `tan`, so a straight line of the wall is a level set of one channel).
fn wall_picture(w: usize, h: usize) -> Image {
    let mut img = Image::new(w, h);
    for (y, row) in img.px.chunks_mut(w * 4).enumerate() {
        let lat = (0.5 - (y as f32 + 0.5) / h as f32) * PI;
        for (x, p) in row.chunks_mut(4).enumerate() {
            let lon = ((x as f32 + 0.5) / w as f32 - 0.5) * TAU;
            let d = [lat.cos() * lon.sin(), lat.sin(), lat.cos() * lon.cos()];
            let (wx, wy) = if d[2] > 0.05 { (d[0] / d[2], d[1] / d[2]) } else { (0.0, 0.0) };
            p.copy_from_slice(&[wx, wy, 0.0, 1.0]);
        }
    }
    img
}

/// Where along `line` (a sequence of channel values, rising or falling) the value `target` is
/// crossed, with linear interpolation between pixel centres. None when it never is.
fn crossing(line: &[f32], target: f32) -> Option<f32> {
    line.windows(2).enumerate().find_map(|(i, w)| {
        let (a, b) = (w[0], w[1]);
        ((a - target) * (b - target) <= 0.0 && a != b).then(|| i as f32 + 0.5 + (target - a) / (b - a))
    })
}

#[test]
fn straight_lines_stay_straight_at_90_degrees() {
    let pic = wall_picture(1440, 720);
    let o = reframed(&pic, &effect(0.0, 0.0, 0.0, 90.0), &cx(1.0, (0, 0)));
    // 90 degrees across the 1440 px side: the focal length is 720 px, so wall x = 0.25 i sits 180 i px from the centre
    for (i, target) in [(-1.0f32, -0.25f32), (1.0, 0.25), (2.0, 0.5)] {
        let xs: Vec<f32> = (0..o.h)
            .map(|y| {
                let row: Vec<f32> = (0..o.w).map(|x| px(&o, x, y)[0]).collect();
                crossing(&row, target).expect("the line is in view")
            })
            .collect();
        let (lo, hi) = xs.iter().fold((f32::MAX, f32::MIN), |(lo, hi), &x| (lo.min(x), hi.max(x)));
        assert!(hi - lo < 0.5, "the vertical line at wall x {target} wanders {} px", hi - lo);
        near(lo, 720.0 + 180.0 * i, 0.5, "and sits where a straight lens puts it");
    }
    for (i, target) in [(1.0f32, 0.25f32), (-1.0, -0.25)] {
        let ys: Vec<f32> = (0..o.w)
            .map(|x| {
                let col: Vec<f32> = (0..o.h).map(|y| px(&o, x, y)[1]).collect();
                crossing(&col, target).expect("the line is in view")
            })
            .collect();
        let (lo, hi) = ys.iter().fold((f32::MAX, f32::MIN), |(lo, hi), &y| (lo.min(y), hi.max(y)));
        assert!(hi - lo < 0.5, "the level line at wall y {target} wanders {} px", hi - lo);
        near(lo, 360.0 - 180.0 * i, 0.5, "and sits where a straight lens puts it");
    }
}

#[test]
fn the_wide_lens_is_monotone_and_reaches_the_full_angle_at_the_edge() {
    let c = cx(1.0, (0, 0));
    for fov in [111.0, 130.0, 150.0] {
        let p = eval(&effect(0.0, 0.0, 0.0, fov), &c, 720, 360);
        assert!(p.active && p.k > 0.0, "fov {fov} is on the wide lens");
        let mut last = lens_angle(p.fov_half, p.k, 0.0);
        near(last, 0.0, 1e-6, "no angle at the centre");
        for i in 1..=300 {
            let rho = i as f32 / 200.0; // out to 1.5, past the edge into the drawn margin
            let t = lens_angle(p.fov_half, p.k, rho);
            assert!(t > last, "fov {fov}: the angle must rise with rho ({last} then {t} at {rho})");
            last = t;
        }
        near(lens_angle(p.fov_half, p.k, 1.0), fov as f32 / 2.0 * PI / 180.0, 1e-5, "the edge of the view is half the field of view");
    }
    // the ends of the blend: straight lens up to 110, equal-angle lens at 150
    let narrow = eval(&effect(0.0, 0.0, 0.0, 110.0), &c, 720, 360);
    assert_eq!(narrow.k, 0.0);
    near(lens_angle(narrow.fov_half, narrow.k, 0.5), (0.5 * narrow.fov_half.tan()).atan(), 1e-6, "straight lens");
    let widest = eval(&effect(0.0, 0.0, 0.0, 150.0), &c, 720, 360);
    assert_eq!(widest.k, 1.0);
    near(lens_angle(widest.fov_half, widest.k, 0.5), 0.5 * widest.fov_half, 1e-6, "equal-angle lens");
}

/// The angle between the view's axis and the ray through the window point `(dx, dy)` of `p`.
fn ray_angle(p: &Reframe360, dx: f32, dy: f32) -> f32 {
    let v = view_ray(p, dx, dy);
    v[0].hypot(v[1]).atan2(v[2]).to_degrees()
}

#[test]
fn field_of_view_is_measured_across_the_longer_side() {
    let pic_size = (720usize, 360usize);
    // a 16:9 frame: 90 degrees across the width
    let wide = eval(&effect(0.0, 0.0, 0.0, 90.0), &cx(1.0, (1600, 900)), pic_size.0, pic_size.1);
    near(wide.half[0] / wide.half[1], 16.0 / 9.0, 1e-3, "a 16:9 window");
    near(ray_angle(&wide, wide.half[0], 0.0), 45.0, 1e-3, "45 degrees to the side edge of 16:9");
    let top = ray_angle(&wide, 0.0, wide.half[1]);
    near(top, (9.0f32 / 16.0).atan().to_degrees(), 1e-3, "and less to its top");
    // a 9:16 frame: 90 degrees from top to bottom, about 59 across
    let tall = eval(&effect(0.0, 0.0, 0.0, 90.0), &cx(1.0, (900, 1600)), pic_size.0, pic_size.1);
    near(tall.half[1] / tall.half[0], 16.0 / 9.0, 1e-3, "a 9:16 window");
    near(ray_angle(&tall, 0.0, tall.half[1]), 45.0, 1e-3, "45 degrees to the top edge of 9:16");
    near(2.0 * ray_angle(&tall, tall.half[0], 0.0), 58.7, 0.1, "about 59 degrees across");
}

/// Applies Motion the way the compositor does for a layer: the layer's centre at the sequence's
/// centre, scaled by `s`, through the engine's own resampler.
fn with_motion(layer: &Image, seq: (u32, u32), s: f64) -> Image {
    let m = Affine::motion(Vec2::new(seq.0 as f64 / 2.0, seq.1 as f64 / 2.0), Vec2::new(s, s), 0.0, Vec2::new(layer.w as f64 / 2.0, layer.h as f64 / 2.0));
    layer.transformed(seq.0 as usize, seq.1 as usize, &m)
}

fn min_alpha(img: &Image) -> f32 {
    img.px.chunks(4).map(|p| p[3]).fold(f32::MAX, f32::min)
}

#[test]
fn fill_scale_covers_the_sequence_and_never_shrinks_the_picture() {
    let layer = (5760, 2880);
    near(fill_scale((1080, 1920), layer) as f32, 1.0, 1e-9, "a vertical reel fits inside the picture's height");
    near(fill_scale((1920, 1080), layer) as f32, 1.0, 1e-9, "so does a landscape one");
    near(fill_scale((2160, 3840), layer) as f32, 3840.0 / 2879.0, 1e-6, "a 4K reel overscales by one pixel of the picture's height");
    near(fill_scale((3440, 1440), layer) as f32, 1.0, 1e-9, "a wide frame fits");
    assert_eq!(fill_scale((5760, 2880), layer), 1.0, "sides equal to the picture's are exactly 100 %");
    assert_eq!(fill_scale((5760, 100), layer), 1.0);
    assert_eq!(fill_scale((100, 2880), layer), 1.0);
    assert_eq!(fill_scale((0, 0), layer), 1.0);
    for bad in [(0, 0), (1, 1), (0, 5), (5, 0), (1, 2880), (5760, 1)] {
        let s = fill_scale((4000, 4000), bad);
        assert!(s.is_finite() && s >= 1.0, "{bad:?}: {s}");
    }
    assert_eq!(fill_scale((1080, 1920), (0, 0)), 1.0, "no picture, no scale");
    assert_eq!(fill_scale((1080, 1920), (1, 1)), 1.0, "a one pixel picture cannot be overscaled");
}

#[test]
fn sequences_are_filled_edge_to_edge_on_a_5760_by_2880_picture() {
    // a flat opaque picture: only coverage matters here, the colours are checked elsewhere
    for seq in [(1080u32, 1920u32), (1920, 1080), (2160, 3840), (3440, 1440), (5760, 2880)] {
        let pic = Image::filled(5760, 2880, [0.25, 0.5, 0.75, 1.0]);
        let s = fill_scale(seq, (5760, 2880));
        let p = eval(&effect(0.0, 0.0, 0.0, 90.0), &cx(1.0, seq), 5760, 2880);
        assert!(p.active);
        near(p.half[0] * 2.0, seq.0 as f32 / s as f32, 1e-2, "the window width is the sequence over the Motion scale");
        near(p.half[1] * 2.0, seq.1 as f32 / s as f32, 1e-2, "and so is its height");
        let mut layer = pic;
        apply(&mut layer, &p);
        let frame = with_motion(&layer, seq, s);
        let lowest = min_alpha(&frame);
        assert!(lowest > 0.9999, "{seq:?}: every pixel of the frame is opaque, edges included ({lowest})");
        for (name, at) in [("left", (0, seq.1 as usize / 2)), ("right", (seq.0 as usize - 1, seq.1 as usize / 2))] {
            assert!(px(&frame, at.0, at.1)[3] > 0.9999, "{seq:?}: the {name} edge is opaque");
        }
    }
}

#[test]
fn the_proxy_frames_the_same_view_as_the_full_picture() {
    let seq = (1920, 1080);
    let e = effect(35.0, 12.0, 4.0, 100.0);
    let full = reframed(&lonlat_picture(5760, 2880), &e, &cx(1.0, seq));
    let proxy = reframed(&lonlat_picture(1664, 832), &e, &cx(0.2889, seq));
    let (pf, pp) = (eval(&e, &cx(1.0, seq), 5760, 2880), eval(&e, &cx(0.2889, seq), 1664, 832));
    // the same window, in the proxy's pixels
    near(pp.half[0], pf.half[0] * 0.2889, 0.05, "window width");
    near(pp.half[1], pf.half[1] * 0.2889, 0.05, "window height");
    // compare the colours the proxy drew with the full picture's, point by point, inside the window
    let (mut sum, mut n) = (0.0f64, 0u32);
    let (x0, x1) = ((pp.centre[0] - pp.half[0]).ceil() as usize + 3, (pp.centre[0] + pp.half[0]).floor() as usize - 3);
    let (y0, y1) = ((pp.centre[1] - pp.half[1]).ceil() as usize + 3, (pp.centre[1] + pp.half[1]).floor() as usize - 3);
    for y in y0..y1 {
        for x in x0..x1 {
            let a = px(&proxy, x, y);
            let fx = pf.centre[0] + (x as f32 + 0.5 - pp.centre[0]) / 0.2889;
            let fy = pf.centre[1] + (y as f32 + 0.5 - pp.centre[1]) / 0.2889;
            let b = full.sample_bilinear(fx, fy);
            assert!(a[3] > 0.999 && b[3] > 0.999);
            sum += ((a[0] - b[0]).abs() + (a[1] - b[1]).abs()) as f64 / 2.0;
            n += 1;
        }
    }
    let mean = sum / n as f64;
    assert!(n > 10_000);
    assert!(mean < 0.02, "the proxy's colours differ from the full picture's by {mean} on average");
}

#[test]
fn an_unknown_sequence_size_uses_the_pictures_own() {
    let e = effect(10.0, 5.0, 0.0, 80.0);
    let own = eval(&e, &cx(1.0, (0, 0)), 720, 360);
    assert_eq!(own, eval(&e, &cx(1.0, (720, 360)), 720, 360));
    assert_eq!(own.half, [360.0, 180.0]);
    assert_eq!(own.centre, [360.0, 180.0]);
    assert_eq!(own.rect, [0, 720, 0, 360], "the margin is clipped to the picture");
    // a proxy of an unknown sequence is the same view at the proxy's size
    let proxy = eval(&e, &cx(0.5, (0, 0)), 360, 180);
    assert_eq!(proxy.half, [180.0, 90.0]);
    // one zero side counts as unknown too
    assert_eq!(eval(&e, &cx(1.0, (0, 1080)), 720, 360), own);
}

#[test]
fn the_drawn_area_is_the_window_plus_two_pixels_and_the_rest_is_transparent() {
    let pic = Image::filled(720, 360, [0.5, 0.5, 0.5, 1.0]);
    let c = cx(1.0, (200, 100));
    let p = eval(&effect(0.0, 0.0, 0.0, 90.0), &c, 720, 360);
    assert_eq!(p.rect, [258, 462, 128, 232]);
    let o = reframed(&pic, &effect(0.0, 0.0, 0.0, 90.0), &c);
    for y in 0..360 {
        for x in 0..720 {
            let inside = (258..462).contains(&x) && (128..232).contains(&y);
            assert_eq!(px(&o, x, y)[3] == 1.0, inside, "pixel {x},{y}");
            if !inside {
                assert_eq!(px(&o, x, y), [0.0; 4]);
            }
        }
    }
}

#[test]
fn it_is_dispatched_by_effect_apply_and_leaves_other_pictures_alone() {
    let e = effect(90.0, 0.0, 0.0, 90.0);
    let mut pic = lonlat_picture(720, 360);
    crate::effects::apply(&mut pic, &e, &cx(1.0, (0, 0)));
    near(px(&pic, 360, 180)[0], 0.75, 2e-3, "through effects::apply");
    // a picture that is not 2:1 is left alone, bit for bit
    let flat = lonlat_picture(640, 360);
    let mut o = flat.clone();
    crate::effects::apply(&mut o, &e, &cx(1.0, (0, 0)));
    assert!(o == flat, "not 2:1: untouched");
    // so is a disabled effect
    let mut off = effect(90.0, 0.0, 0.0, 90.0);
    off.enabled = false;
    let mut o = lonlat_picture(720, 360);
    crate::effects::apply(&mut o, &off, &cx(1.0, (0, 0)));
    assert!(o == lonlat_picture(720, 360), "disabled: untouched");
    // the op runs on the GPU when its numbers are finite
    // (`gpu_ok` is also true for an inactive op, so the op must be live as well)
    let op = crate::gpufx::FxOp::eval(&e, &cx(1.0, (0, 0)), 720, 360);
    assert!(op.as_ref().is_some_and(|op| op.gpu_ok()));
    assert!(matches!(op, Some(crate::gpufx::FxOp::Reframe360(p)) if p.active), "the op is active");
    assert!(crate::gpufx::GPU_EFFECTS.contains(&ID));
}

#[test]
fn field_of_view_is_clamped_and_non_finite_values_do_nothing() {
    let c = cx(1.0, (0, 0));
    let fov_of = |fov: f64| eval(&effect(0.0, 0.0, 0.0, fov), &c, 720, 360);
    near(fov_of(1e9).fov_half, 75.0f32.to_radians(), 1e-6, "1e9 is 150 degrees");
    near(fov_of(-5.0).fov_half, 15.0f32.to_radians(), 1e-6, "-5 is 30 degrees");
    near(fov_of(10.0).fov_half, 15.0f32.to_radians(), 1e-6, "10 is 30 degrees");
    assert!(fov_of(1e9).active && fov_of(-5.0).active);
    let pic = lonlat_picture(72, 36);
    let hostile = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY];
    for bad in hostile {
        for (i, e) in [effect(0.0, 0.0, 0.0, bad), effect(bad, 0.0, 0.0, 90.0), effect(0.0, bad, 0.0, 90.0), effect(0.0, 0.0, bad, 90.0)].iter().enumerate() {
            let p = eval(e, &cx(1.0, (0, 0)), 72, 36);
            assert!(!p.active, "{bad} in parameter {i} makes the effect do nothing");
            assert!(p.is_finite());
            let mut o = pic.clone();
            apply(&mut o, &p);
            assert!(o == pic, "and the picture is untouched");
        }
    }
    // a huge but finite angle is a valid turn, and no pixel is ever not a number
    let big = eval(&effect(1e300, -1e300, 3e200, 90.0), &c, 72, 36);
    assert!(big.active && big.is_finite());
    let mut o = pic.clone();
    apply(&mut o, &big);
    assert!(o.px.iter().all(|v| v.is_finite()));
}

#[test]
fn pictures_that_are_not_two_to_one_and_tiny_ones_are_left_alone() {
    let e = effect(30.0, 10.0, 5.0, 100.0);
    for (w, h) in [(0usize, 0usize), (1, 1), (1, 0), (0, 1), (160, 90), (90, 160), (640, 360), (1000, 494), (1000, 506)] {
        let p = eval(&e, &cx(1.0, (0, 0)), w, h);
        assert!(!p.active, "{w}x{h} is not a 2:1 picture");
        let mut img = Image::new(w, h);
        for (i, v) in img.px.iter_mut().enumerate() {
            *v = (i % 7) as f32 / 7.0;
        }
        let before = img.clone();
        apply(&mut img, &p);
        assert!(img == before, "{w}x{h} is untouched");
    }
    // within one per cent of 2:1 is a 360 picture
    for (w, h) in [(1000usize, 500usize), (1000, 497), (1000, 503), (2, 1)] {
        assert!(eval(&e, &cx(1.0, (0, 0)), w, h).active, "{w}x{h} is 2:1");
        let mut img = Image::filled(w, h, [0.5, 0.25, 0.125, 1.0]);
        apply(&mut img, &eval(&e, &cx(1.0, (0, 0)), w, h));
        assert!(img.px.iter().all(|v| v.is_finite()));
    }
}

#[test]
fn hostile_sizes_and_scales_never_panic_or_give_non_finite_pixels() {
    let e = effect(10.0, 20.0, 30.0, 120.0);
    let pic = lonlat_picture(64, 32);
    for px_scale in [0.0f32, -1.0, f32::NAN, f32::INFINITY, 1e-30, 1e30, 1.0] {
        for seq in [(0, 0), (1, 1), (u32::MAX, u32::MAX), (u32::MAX, 1), (1, u32::MAX), (1920, 1080)] {
            let p = eval(&e, &cx(px_scale, seq), 64, 32);
            assert!(p.is_finite(), "{px_scale} {seq:?}");
            let mut o = pic.clone();
            apply(&mut o, &p);
            assert!(o.px.iter().all(|v| v.is_finite()), "{px_scale} {seq:?}");
            if !p.active {
                assert!(o == pic, "{px_scale} {seq:?}: untouched");
            }
        }
    }
    assert!(!eval(&e, &cx(0.0, (0, 0)), 64, 32).active);
    assert!(!eval(&e, &cx(f32::NAN, (0, 0)), 64, 32).active);
    // a plan that was made for another picture size never reaches outside the picture
    let p = eval(&e, &cx(1.0, (4000, 3000)), 6400, 3200);
    let mut small = pic.clone();
    apply(&mut small, &p);
    assert!(small.px.iter().all(|v| v.is_finite()));
    apply(&mut Image::new(0, 0), &p);
}

#[test]
fn is_equirect_accepts_two_to_one_within_one_per_cent() {
    assert!(is_equirect(5760, 2880));
    assert!(is_equirect(480, 240));
    assert!(is_equirect(5800, 2880), "0.7 per cent off still counts");
    assert!(!is_equirect(5900, 2880), "2.4 per cent off does not");
    assert!(!is_equirect(1920, 1080));
    assert!(!is_equirect(0, 0) && !is_equirect(10, 0) && !is_equirect(0, 10));
}
