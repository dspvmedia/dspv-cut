//! 360 Reframe on the GPU: the WGSL op against the CPU reference (`FxOp::Reframe360`), the composited
//! picture against the CPU plan, hostile values, and a no-GPU check that `fx.wgsl` is valid WGSL.
//! Generated pictures only.
//!
//! Tolerance: the op's output, read back as f32, must agree with the CPU reference to 5e-4 on every
//! channel (the bar Scene Grade's own test uses), plus [`POSITION_ALLOWANCE`] of the CPU picture's
//! local gradient (see there). It is an absolute difference on values in 0..1, a stricter bar than
//! Scene Grade's relative one. The lookup is trig (`tan`, `atan`, `sin`, `cos`, `atan2`, `asin`), so
//! this effect cannot meet the generic 1e-4 of `fx_tests`; the test picture is smooth and seamless for
//! the same reason (a coordinate error of a thousandth of a pixel is then a thousandth of the
//! picture's slope, not of a black-to-white step).

use super::blend_tests::{device, interior, stats8};
use super::*;
use filmcraft_geom::Affine;
use filmcraft_project::{EffectInstance, ParamValue, find_effect};
use filmcraft_render::Blend;
use filmcraft_render::effects::FxCtx;
use filmcraft_render::gpufx::FxOp;
use filmcraft_render::plan::{FramePlan, LayerFx, PlanLayer, execute_cpu};
use filmcraft_render::reframe360::{self, Reframe360};
use filmcraft_time::Tick;

fn cx(seq_size: (u32, u32)) -> FxCtx<'static> {
    FxCtx {
        t: Tick::ZERO,
        px_scale: 1.0,
        mask_scale: 1.0,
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
    let mut e = find_effect(reframe360::ID).expect("reframe_360 is declared").instance();
    for (k, v) in [("pan", pan), ("tilt", tilt), ("roll", roll), ("fov", fov)] {
        e.params.get_mut(k).expect("parameter").value = ParamValue::Float(v);
    }
    e
}

fn half(v: f32) -> f32 {
    super::blend_tests::f16_to_f32(f32_to_f16(v))
}

/// A smooth 2:1 equirectangular picture, continuous across the seam like a real 360 frame: red and
/// green are the cosine and sine of the longitude (together they name it uniquely), blue is the
/// latitude as a fraction, with a gentle wave on top. Alpha 1. Every value is representable in half
/// floats (the upload format), so the GPU and the CPU start from the same numbers. A picture with a
/// jump at the seam (red running 0 to 1 across the width) would turn a thousandth of a pixel of
/// coordinate error there into a thousandth of the whole range.
fn picture(w: u32, h: u32) -> Vec<f32> {
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let (u, v) = ((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32);
            let lon = std::f32::consts::TAU * u;
            let wave = 0.04 * (3.0 * lon).sin() * (std::f32::consts::PI * v).sin();
            px.extend_from_slice(&[0.5 + 0.45 * lon.cos(), 0.5 + 0.45 * lon.sin(), (v + wave).clamp(0.0, 1.0), 1.0].map(half));
        }
    }
    px
}

/// The window sizes a reel and a landscape sequence ask for.
const WINDOWS: [(u32, u32); 2] = [(1080, 1920), (1920, 1080)];

/// (fov, pan, tilt, roll) rows: the brief's table in full (plus pan 180, which puts the picture's seam
/// at the window's centre), then combined angles over the wide fovs
/// so a transposed or reordered matrix in the shader cannot hide behind a single-axis case.
fn table() -> Vec<(f64, f64, f64, f64)> {
    let mut rows = Vec::new();
    for fov in [30.0, 90.0, 109.0, 111.0, 150.0] {
        for pan in [0.0, 45.0, 180.0, 370.0] {
            for tilt in [0.0, 60.0, -89.0] {
                for roll in [0.0, 30.0] {
                    rows.push((fov, pan, tilt, roll));
                }
            }
        }
    }
    for fov in [30.0, 90.0, 110.0, 130.0, 150.0] {
        for (pan, tilt, roll) in [(90.0, 45.0, 90.0), (35.0, 12.0, 4.0), (-120.0, -25.0, -70.0)] {
            rows.push((fov, pan, tilt, roll));
        }
    }
    rows
}

fn cpu_image(w: u32, h: u32, px: &[f32]) -> filmcraft_render::Image {
    filmcraft_render::Image { w: w as usize, h: h as usize, px: px.to_vec() }
}

/// How far off the GPU's sample position may be, as a fraction of one window pixel, before the
/// comparison fails. Where the CPU picture steps by `g` between neighbouring window pixels, a position
/// error of this size moves a value by this fraction of `g`.
///
/// A flat limit is wrong near the poles. A pixel looking almost straight along the vertical axis
/// has a ray whose horizontal part is tiny (its distance from the axis, `rho`, can be a few ten
/// thousandths), and longitude is `atan2` of that tiny horizontal part. A rounding difference in the
/// ray of about 1e-7 (WGSL leaves the precision of `sin`, `cos`, `atan` and the rest to the GPU, so
/// another adapter rounds differently) becomes a longitude error of about 1e-7 / `rho`, and the
/// window pixel's own step in longitude grows by the same 1 / `rho`. The picture changes quickly
/// across the window there (by tenths of the range per pixel), so the same small share of a pixel
/// is a large absolute difference. Measured on Metal, the difference times `rho` stays near 1e-7
/// over three decades of `rho`. Far from a pole the same share of a pixel is a tiny difference and
/// the flat 5e-4 governs. The allowance is zero where the picture is flat, and a wrong matrix or a
/// clamped seam still fails, as does a window point off by 0.05 of a pixel near a pole. (The flat
/// 5e-4 itself cannot see a lookup into the picture that is shifted by less than about 0.2 of a
/// source pixel: this picture changes by under 3e-3 per pixel.)
const POSITION_ALLOWANCE: f32 = 0.02;

/// The largest step, in channel `ch` of `img` (`w` pixels wide), from the pixel at `(x, y)` to one of
/// its four neighbours that lies inside `rect` (`[x0, x1, y0, y1)`, as `Reframe360::rect`). Zero for
/// a pixel outside `rect`, where both sides are transparent black and there is no picture to measure.
fn local_gradient(img: &[f32], w: usize, x: usize, y: usize, ch: usize, rect: [usize; 4]) -> f32 {
    let [x0, x1, y0, y1] = rect;
    if x < x0 || x >= x1 || y < y0 || y >= y1 {
        return 0.0;
    }
    let at = |xx: usize, yy: usize| img[(yy * w + xx) * 4 + ch];
    let here = at(x, y);
    let mut g = 0f32;
    for (nx, ny, inside) in [(x.wrapping_sub(1), y, x > x0), (x + 1, y, x + 1 < x1), (x, y.wrapping_sub(1), y > y0), (x, y + 1, y + 1 < y1)] {
        if inside {
            g = g.max((at(nx, ny) - here).abs());
        }
    }
    g
}

/// The pixels on the rectangle's edge: inside it the picture is drawn (alpha 1 here), one step
/// outside it nothing is. Checked on both the GPU and the CPU image.
fn check_rect_edge(p: &Reframe360, w: usize, img: &[f32], what: &str) {
    let [x0, x1, y0, y1] = p.rect.map(|v| v as usize);
    let a = |x: usize, y: usize| img[(y * w + x) * 4 + 3];
    let (ym, xm) = ((y0 + y1) / 2, (x0 + x1) / 2);
    assert!((a(x0, ym) - 1.0).abs() < 1e-6 && (a(x1 - 1, ym) - 1.0).abs() < 1e-6, "{what}: the rect's first and last columns are drawn");
    assert!((a(xm, y0) - 1.0).abs() < 1e-6 && (a(xm, y1 - 1) - 1.0).abs() < 1e-6, "{what}: the rect's first and last rows are drawn");
    if x0 > 0 {
        assert_eq!(a(x0 - 1, ym), 0.0, "{what}: left of the rect is transparent");
    }
    if x1 < w {
        assert_eq!(a(x1, ym), 0.0, "{what}: right of the rect is transparent");
    }
}

/// The op on the GPU against the CPU reference, on the working image read back as f32.
#[test]
fn gpu_matches_cpu() {
    let Some((dev, q)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let mut c = GpuCompositor::new(&dev, &q);
    assert!(c.fx.is_some(), "the effect stage did not build on this device");
    let (w, h) = (1024u32, 512u32);
    let px = picture(w, h);
    let frame = VideoFrame::rgba_f32(w, h, px.clone());
    let mut worst_all = (0f32, String::new());
    let mut cases = 0;
    for (fov, pan, tilt, roll) in table() {
        for win in WINDOWS {
            let label = format!("fov {fov} pan {pan} tilt {tilt} roll {roll} window {}x{}", win.0, win.1);
            let op = FxOp::eval(&effect(pan, tilt, roll, fov), &cx(win), w as usize, h as usize).expect("reframe_360 has a GPU op");
            let FxOp::Reframe360(p) = &op else { panic!("not a reframe op") };
            assert!(p.active && op.gpu_ok(), "{label}");
            let mut cpu = cpu_image(w, h, &px);
            op.apply(&mut cpu);
            let (_, _, gpu) = c.effect_image(&frame, &LayerFx { size: (w, h), decimation: 1, turns: 0, ops: vec![op.clone()] }).expect("effect image");
            assert_eq!(gpu.len(), cpu.px.len(), "{label}");
            let [x0, x1, y0, y1] = p.rect.map(|v| v as usize);
            let rect = [x0, x1.min(w as usize), y0, y1.min(h as usize)];
            let mut worst = 0f32;
            for (i, (a, b)) in cpu.px.iter().zip(&gpu).enumerate() {
                assert!(b.is_finite(), "{label}: non-finite GPU value");
                let diff = (a - b).abs();
                worst = worst.max(diff);
                if diff > 5e-4 {
                    // only now is the gradient worth computing: the allowance never goes below 5e-4
                    let (x, y, ch) = ((i / 4) % w as usize, i / 4 / w as usize, i % 4);
                    let grad = local_gradient(&cpu.px, w as usize, x, y, ch, rect);
                    let allowed = 5e-4 + POSITION_ALLOWANCE * grad;
                    assert!(
                        diff <= allowed,
                        "{label}: GPU differs from the CPU by {diff:.2e} at ({x}, {y}) channel {ch} (gradient {grad:.2e}, allowed {allowed:.2e})"
                    );
                }
            }
            check_rect_edge(p, w as usize, &gpu, &label);
            check_rect_edge(p, w as usize, &cpu.px, &label);
            if worst > worst_all.0 {
                worst_all = (worst, label);
            }
            cases += 1;
        }
    }
    eprintln!("reframe360 parity: {cases} cases, worst max difference {:.2e} ({})", worst_all.0, worst_all.1);
}

/// A 2:1 picture that jumps at the seam: red is the column's position (0 at the left edge, 1 at the
/// right edge), so the last column and the first are at opposite ends. Green is the row's position.
/// Blue is 0.25, alpha 1; every value is a half float.
fn ramp_picture(w: u32, h: u32) -> Vec<f32> {
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            px.extend_from_slice(&[(x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32, 0.25, 1.0].map(half));
        }
    }
    px
}

/// Samples that straddle the seam are blended across it, not clamped at the picture's edge. With pan
/// 180 the seam runs through the middle of the window, and the picture's red jumps from 1 to 0 there,
/// so a shader that clamped the column index would give a hard step in the wrong place and a flat
/// ramp end, differing from the CPU by a large part of the range.
///
/// The picture jumps, so a coordinate that differs by a thousandth of a pixel moves a value by up to a
/// thousandth of the jump. The comparison therefore allows each pixel [`POSITION_ALLOWANCE`] (2 %) of
/// the CPU result's local gradient (the largest step to a neighbour in red) on top of the usual 5e-4:
/// a coordinate off by 0.02 of an output pixel passes, a wrong seam cannot.
#[test]
fn the_seam_wraps_like_the_cpu() {
    let Some((dev, q)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let mut c = GpuCompositor::new(&dev, &q);
    let (w, h) = (1024u32, 512u32);
    let px = ramp_picture(w, h);
    let frame = VideoFrame::rgba_f32(w, h, px.clone());
    for (pan, tilt, fov) in [(180.0, 0.0, 90.0), (180.0, 30.0, 60.0), (170.0, -20.0, 110.0)] {
        let label = format!("pan {pan} tilt {tilt} fov {fov}");
        let win = (960u32, 540u32);
        let op = FxOp::eval(&effect(pan, tilt, 0.0, fov), &cx(win), w as usize, h as usize).expect("op");
        let FxOp::Reframe360(p) = &op else { panic!("not a reframe op") };
        let rect = p.rect.map(|v| v as usize);
        let mut cpu = cpu_image(w, h, &px);
        op.apply(&mut cpu);
        let (_, _, gpu) = c.effect_image(&frame, &LayerFx { size: (w, h), decimation: 1, turns: 0, ops: vec![op.clone()] }).expect("effect image");
        let red = |img: &[f32], x: usize, y: usize| img[(y * w as usize + x) * 4];
        let [x0, x1, y0, y1] = rect;
        let (mut steep, mut compared, mut worst) = (0usize, 0usize, 0f32);
        for y in y0 + 1..y1 - 1 {
            for x in x0 + 1..x1 - 1 {
                let here = red(&cpu.px, x, y);
                let grad = local_gradient(&cpu.px, w as usize, x, y, 0, rect);
                if grad > 0.1 {
                    steep += 1;
                }
                let diff = (here - red(&gpu, x, y)).abs();
                let allowed = 5e-4 + POSITION_ALLOWANCE * grad;
                assert!(diff <= allowed, "{label}: red at ({x}, {y}) is {} on the GPU and {here} on the CPU (gradient {grad})", red(&gpu, x, y));
                worst = worst.max(diff);
                compared += 1;
            }
        }
        // the seam is in view: a column of steep pixels the whole height of the window (more than a
        // few hundred), otherwise this test would be proving nothing
        assert!(steep > (y1 - y0) / 2, "{label}: only {steep} steep pixels; the seam is not in the window");
        eprintln!("seam {label}: {compared} pixels compared, {steep} steep, worst red difference {worst:.2e}");
    }
}

/// The sequence the command builds: the layer is the whole picture, the effect draws the window, and
/// the clip's Motion scale ([`reframe360::fill_scale`]) blows the window up over the sequence. The
/// composited 8-bit picture of the GPU against the CPU plan, away from the layer's outline.
#[test]
fn the_full_pipeline_matches() {
    let Some((dev, q)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let mut c = GpuCompositor::new(&dev, &q);
    let (w, h) = (1024u32, 512u32);
    let frame = Arc::new(VideoFrame::rgba_f32(w, h, picture(w, h)));
    // (sequence, pan, tilt, roll, fov): a small reel inside the picture (Motion 100 %), and a larger
    // sequence than the picture (Motion above 100 %, the window resampled up)
    let sequences = [((270u32, 480u32), (45.0, 20.0, 6.0, 100.0)), ((1280, 720), (-30.0, 35.0, -12.0, 120.0)), ((720, 1280), (200.0, -10.0, 4.0, 60.0))];
    for ((sw, sh), (pan, tilt, roll, fov)) in sequences {
        let op = FxOp::eval(&effect(pan, tilt, roll, fov), &cx((sw, sh)), w as usize, h as usize).expect("op");
        assert!(op.gpu_ok());
        let s = reframe360::fill_scale((sw, sh), (w, h));
        // layer pixel (0..w, 0..h) -> centred on the sequence, scaled by the Motion scale
        let m = Affine::translate(sw as f64 / 2.0, sh as f64 / 2.0)
            .then_apply(&Affine::scale(s, s))
            .then_apply(&Affine::translate(-(w as f64) / 2.0, -(h as f64) / 2.0));
        let layer = PlanLayer {
            fx: Some(Arc::new(LayerFx { size: (w, h), decimation: 1, turns: 0, ops: vec![op] })),
            ..PlanLayer::new(frame.clone(), m, 1.0, Blend::Normal)
        };
        let plan = FramePlan::Layers { width: sw as usize, height: sh as usize, layers: vec![layer] };
        let cpu = execute_cpu(&plan).over_black_rgba8();
        c.composite(&plan);
        let (gw, gh, gpu) = c.read_output().expect("readback");
        assert_eq!((gw, gh), (sw, sh));
        let keep = interior(&plan);
        let (p99, mean, max) = stats8(&cpu, &gpu, &keep);
        eprintln!("pipeline {sw}x{sh} fov {fov}: p99 {p99}, mean {mean:.3}, max {max}");
        assert!(p99 <= 6, "{sw}x{sh}: p99 difference {p99}");
        assert!(mean < 1.5, "{sw}x{sh}: mean difference {mean}");
        // the picture is not black: the reframed view is there
        assert!(gpu.chunks(4).any(|p| p[0] > 40), "{sw}x{sh}: nothing was drawn");
    }
}

/// Non-finite numbers never reach the shader: `gpu_ok` is false and the CPU path leaves the picture
/// exactly as it was, with no non-finite pixel.
#[test]
fn hostile_values_stay_off_the_gpu() {
    let good = FxOp::eval(&effect(10.0, 5.0, 0.0, 90.0), &cx((540, 960)), 1024, 512).expect("op");
    let FxOp::Reframe360(base) = good else { panic!("not a reframe op") };
    assert!(base.active && FxOp::Reframe360(base).gpu_ok());
    let bad = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY];
    let mut broken: Vec<Reframe360> = Vec::new();
    for v in bad {
        let mut p = base;
        p.rot[1][2] = v;
        broken.push(p);
        let mut p = base;
        p.fov_half = v;
        broken.push(p);
        let mut p = base;
        p.k = v;
        broken.push(p);
        let mut p = base;
        p.half[0] = v;
        broken.push(p);
        let mut p = base;
        p.centre[1] = v;
        broken.push(p);
    }
    let src = picture(64, 32);
    for p in broken {
        let op = FxOp::Reframe360(p);
        assert!(!op.gpu_ok(), "{p:?}");
        let mut img = cpu_image(64, 32, &src);
        op.apply(&mut img);
        assert_eq!(img.px, src, "the CPU leaves a non-finite effect alone");
    }
    // non-finite parameters in the project file make the effect a no-op that is safe on either side
    for bad in [f64::NAN, f64::INFINITY] {
        for e in [effect(bad, 0.0, 0.0, 90.0), effect(0.0, bad, 0.0, 90.0), effect(0.0, 0.0, bad, 90.0), effect(0.0, 0.0, 0.0, bad)] {
            let op = FxOp::eval(&e, &cx((540, 960)), 64, 32).expect("op");
            assert!(op.gpu_ok());
            let mut img = cpu_image(64, 32, &src);
            op.apply(&mut img);
            assert_eq!(img.px, src);
        }
    }
    // an effect that is switched off pushes no GPU pass, so the GPU gives the picture back like the CPU
    let Some((dev, q)) = device() else {
        eprintln!("no GPU adapter; skipping the GPU half");
        return;
    };
    let mut c = GpuCompositor::new(&dev, &q);
    let (w, h) = (64u32, 32u32);
    let frame = VideoFrame::rgba_f32(w, h, src.clone());
    for e in [effect(f64::NAN, 0.0, 0.0, 90.0), effect(0.0, 0.0, 0.0, 90.0)] {
        // the first is switched off by its NaN, the second is a live effect: both must agree with the CPU
        let op = FxOp::eval(&e, &cx((40, 60)), w as usize, h as usize).expect("op");
        let mut cpu = cpu_image(w, h, &src);
        op.apply(&mut cpu);
        let (_, _, gpu) = c.effect_image(&frame, &LayerFx { size: (w, h), decimation: 1, turns: 0, ops: vec![op] }).expect("effect image");
        let worst = cpu.px.iter().zip(&gpu).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
        assert!(worst < 5e-4, "difference {worst:.2e}");
    }
}

/// `fx.wgsl` parses and validates without a GPU. A syntax error in this one file would turn the whole
/// effect stage off on a device, and CI has no GPU.
#[test]
fn the_shader_module_parses() {
    let src = include_str!("fx.wgsl");
    let module = naga::front::wgsl::parse_str(src).unwrap_or_else(|e| panic!("fx.wgsl does not parse:\n{}", e.emit_to_string(src)));
    let mut v = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty());
    if let Err(e) = v.validate(&module) {
        panic!("fx.wgsl does not validate:\n{}", e.emit_to_string(src));
    }
    let entries: Vec<&str> = module.entry_points.iter().map(|e| e.name.as_str()).collect();
    assert!(entries.contains(&"fx_px") && entries.contains(&"fx_run"), "{entries:?}");
}
