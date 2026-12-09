//! 360 Reframe (`reframe_360`): a flat view out of a 360 picture, for turning one equirectangular
//! clip into a reel that follows the subject.
//!
//! The clip's picture is 2:1 and covers the whole sphere: x is longitude -180 to 180 degrees, y is
//! latitude 90 to -90 degrees, longitude 0 and latitude 0 in the middle. The effect draws a window
//! the size of the *sequence* frame, in the clip's own pixels, centred, and leaves the rest of the
//! layer transparent. The clip's Motion is then set to [`fill_scale`], the scale at which that window
//! covers the sequence (100 % unless the sequence is larger than the picture), so the picture is
//! resampled once and only the sequence's worth of pixels is computed. When the sequence is larger
//! than the picture the scale is one picture pixel more than an exact fit: with an exact fit the
//! frame's edge rows would sit half a pixel inside the picture's edge, where the compositor's resample
//! blends in transparency from outside it and leaves them partly see-through.
//!
//! For a pixel at `(dx, dy)` from the window's centre (x right, y down):
//!
//! ```text
//! r     = hypot(dx, dy)
//! rho   = r / max(half width, half height)       1 at the middle of the window's longer side
//! theta = (1 - k) * atan(rho * tan(h)) + k * rho * h         h = fov / 2, k = smoothstep(110, 150, fov)
//! ray   = (sin(theta) * dx / r, -sin(theta) * dy / r, cos(theta))    the view axis is +z, y is up
//! dir   = R * ray                                R = Ry(pan) * Rx(tilt) * Rz(roll)
//! ```
//!
//! then longitude is `atan2(dir.x, dir.z)` and latitude `asin(dir.y)`, and the picture is sampled
//! bilinearly there, wrapping across the seam and clamping at the poles.
//!
//! * **Field of View** is measured across the longer side of the frame, so a vertical reel at 90
//!   degrees is 90 degrees top to bottom (about 59 across), not 90 across and stretched.
//! * Up to 110 degrees the lens is straight-line (`k = 0`); from 110 to 150 it blends toward an
//!   equal-angle ("action camera") lens, so the edge of a very wide view stays a real direction.
//! * Positive Pan looks right, positive Tilt looks up, positive Roll turns the picture clockwise.
//! * Pixel aspect ratio is ignored: X5 clips and reel sequences are square-pixel.
//! * A picture that is not 2:1 (within one per cent) is left untouched, and so is anything with a
//!   non-finite number in it. Field of View is clamped to 30 to 150 degrees.
//!
//! **Effects after 360 Reframe** work on the whole 2:1 layer, not on the view. Colour-only effects
//! are fine. Effects that depend on position or spread pixels (a vignette, a blur, a sharpen) act
//! on the whole 360 picture: a vignette is sized and centred on it and falls mostly outside the
//! view, and a blur wider than the 2 px margin pulls the transparent rest of the layer into the
//! frame edge. Put them before 360 Reframe, or wait for the follow-up (known, not built): handing
//! later effects a layer the size of the view.
//!
//! [`eval`] turns the parameters into a [`Reframe360`] of plain numbers (the same ones a GPU op
//! would be given); [`apply`] is the CPU reference. The per-pixel maths is `f32`.

use std::f32::consts::{PI, TAU};

use filmcraft_project::EffectInstance;
use rayon::prelude::*;

use crate::effects::FxCtx;
use crate::image::Image;

// DSPV: aiming the view by dragging in the Program monitor (pointer maths only).
pub mod aim;

/// The effect's id. It is not a `vr_` id: those belong to the CPU-only immersive code.
pub const ID: &str = "reframe_360";

/// Smallest and largest Field of View, degrees.
const MIN_FOV: f64 = 30.0;
const MAX_FOV: f64 = 150.0;
/// The lens is straight-line up to this Field of View and fully equal-angle at [`MAX_FOV`].
const WIDE_FROM_FOV: f64 = 110.0;
/// How far from 2:1 a picture may be and still count as a 360 picture.
const SQUARE_TOLERANCE: f64 = 0.01;
/// Pixels drawn beyond the window on every side, so the compositor's resample of the window's edge
/// finds real picture there and not transparency.
const MARGIN: f64 = 2.0;
/// A window with a half side below this (working pixels) is not a window.
const MIN_HALF: f32 = 1e-6;

/// One evaluated 360 Reframe.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reframe360 {
    /// View direction to sphere direction: `R = Ry(pan) * Rx(tilt) * Rz(roll)`.
    pub rot: [[f32; 3]; 3],
    /// Half the Field of View (clamped to 30..150 degrees), radians.
    pub fov_half: f32,
    /// Wide-view blend, `smoothstep(110, 150, fov)`: 0 is a straight-line lens, 1 an equal-angle lens.
    pub k: f32,
    /// Working pixels drawn, `[x0, x1, y0, y1)`: the window plus 2 px on every side, clipped to the picture.
    pub rect: [u32; 4],
    /// Half the window's width and height, working pixels.
    pub half: [f32; 2],
    /// The window's centre, working pixels (the picture's centre).
    pub centre: [f32; 2],
    /// False: leave the picture untouched (not 2:1, or a non-finite input).
    pub active: bool,
}

impl Reframe360 {
    /// The effect that does nothing.
    fn off() -> Self {
        Self {
            rot: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            fov_half: std::f32::consts::FRAC_PI_4,
            k: 0.0,
            rect: [0; 4],
            half: [1.0, 1.0],
            centre: [0.0; 2],
            active: false,
        }
    }

    /// Whether every number is finite (a GPU op is only given finite numbers).
    pub fn is_finite(&self) -> bool {
        self.rot.iter().flatten().all(|v| v.is_finite())
            && self.fov_half.is_finite()
            && self.k.is_finite()
            && self.half.iter().all(|v| v.is_finite())
            && self.centre.iter().all(|v| v.is_finite())
    }
}

/// The Motion scale (1.0 = 100 %) at which the window covers the sequence: the larger of the two
/// axes' scales, where an axis needs `seq / (layer - 1)` if the sequence side is larger than the
/// picture's and 1 otherwise. `layer_full` is the clip's picture at full resolution; a side of 0
/// or 1 pixel cannot be overscaled and counts as 1.
pub fn fill_scale(seq: (u32, u32), layer_full: (u32, u32)) -> f64 {
    let axis = |seq: u32, layer: u32| if seq > layer && layer > 1 { f64::from(seq) / f64::from(layer - 1) } else { 1.0 };
    axis(seq.0, layer_full.0).max(axis(seq.1, layer_full.1))
}

/// Whether a `w` x `h` picture counts as a 360 (equirectangular) picture: twice as wide as it is
/// tall, within one per cent. [`eval`] and the `clip.reframe360` command both ask this, so they can
/// never disagree about which clips the effect works on.
pub fn is_equirect(w: u32, h: u32) -> bool {
    w > 0 && h > 0 && (f64::from(w) / f64::from(h) / 2.0 - 1.0).abs() <= SQUARE_TOLERANCE
}

/// Evaluate the effect for a `w` x `h` working picture. Nothing in it is trusted: a project file
/// can hold any number.
pub fn eval(e: &EffectInstance, cx: &FxCtx, w: usize, h: usize) -> Reframe360 {
    let off = Reframe360::off();
    if w == 0 || h == 0 || w > u32::MAX as usize || h > u32::MAX as usize {
        return off;
    }
    if !is_equirect(w as u32, h as u32) {
        return off;
    }
    let (pan, tilt, roll, fov) = (e.f64_at("pan", cx.t), e.f64_at("tilt", cx.t), e.f64_at("roll", cx.t), e.f64_at("fov", cx.t));
    let px_scale = f64::from(cx.px_scale);
    if ![pan, tilt, roll, fov, px_scale].iter().all(|v| v.is_finite()) || px_scale <= 0.0 {
        return off;
    }
    let fov = fov.clamp(MIN_FOV, MAX_FOV);

    // the window: the sequence's frame in the clip's own pixels, shrunk by the Motion scale that
    // will blow it back up; an unknown sequence size means the picture's own
    let (wf, hf) = (w as f64, h as f64);
    let full = |v: f64| (v / px_scale).round().clamp(1.0, f64::from(u32::MAX)) as u32;
    let (win_w, win_h) = if cx.seq_size.0 == 0 || cx.seq_size.1 == 0 {
        (wf, hf)
    } else {
        let s = fill_scale(cx.seq_size, (full(wf), full(hf)));
        (f64::from(cx.seq_size.0) * px_scale / s, f64::from(cx.seq_size.1) * px_scale / s)
    };
    let half = [(win_w / 2.0) as f32, (win_h / 2.0) as f32];
    if !(half[0] >= MIN_HALF && half[1] >= MIN_HALF) {
        return off;
    }
    let span = |c: f64, half: f64, limit: f64| -> (u32, u32) {
        let lo = (c - half).floor() - MARGIN;
        let hi = (c + half).ceil() + MARGIN;
        (lo.clamp(0.0, limit) as u32, hi.clamp(0.0, limit) as u32)
    };
    let (x0, x1) = span(wf / 2.0, win_w / 2.0, wf);
    let (y0, y1) = span(hf / 2.0, win_h / 2.0, hf);

    let out = Reframe360 {
        rot: rotation(pan, tilt, roll),
        fov_half: (fov / 2.0).to_radians() as f32,
        k: wide_blend(fov),
        rect: [x0, x1, y0, y1],
        half,
        centre: [(wf / 2.0) as f32, (hf / 2.0) as f32],
        active: true,
    };
    if out.is_finite() { out } else { off }
}

/// The wide-view blend `smoothstep(110, 150, fov)`: 0 is a straight-line lens, 1 an equal-angle lens.
fn wide_blend(fov: f64) -> f32 {
    let t = ((fov - WIDE_FROM_FOV) / (MAX_FOV - WIDE_FROM_FOV)).clamp(0.0, 1.0);
    (t * t * (3.0 - 2.0 * t)) as f32
}

/// `R = Ry(pan) * Rx(tilt) * Rz(roll)`, degrees in, the order the Rotate Sphere effect uses. The
/// view ray has +y up, so Tilt's sine is negated against a textbook `Rx` to make positive Tilt look
/// up. Angles are reduced to a turn in `f64` first, so 370 is exactly 10.
fn rotation(pan: f64, tilt: f64, roll: f64) -> [[f32; 3]; 3] {
    let sc = |deg: f64| deg.rem_euclid(360.0).to_radians().sin_cos();
    let ((sy, cy), (sx, cx), (sz, cz)) = (sc(pan), sc(tilt), sc(roll));
    let rx = [[1.0, 0.0, 0.0], [0.0, cx, sx], [0.0, -sx, cx]];
    let ry = [[cy, 0.0, sy], [0.0, 1.0, 0.0], [-sy, 0.0, cy]];
    let rz = [[cz, -sz, 0.0], [sz, cz, 0.0], [0.0, 0.0, 1.0]];
    let mul = |a: [[f64; 3]; 3], b: [[f64; 3]; 3]| {
        let mut o = [[0.0; 3]; 3];
        for (i, row) in o.iter_mut().enumerate() {
            for (j, v) in row.iter_mut().enumerate() {
                *v = (0..3).map(|k| a[i][k] * b[k][j]).sum();
            }
        }
        o
    };
    mul(ry, mul(rx, rz)).map(|row| row.map(|v| v as f32))
}

/// The angle from the view axis, radians, of the ray through the point at `rho` (1 = the middle of
/// the window's longer side).
fn lens_angle(fov_half: f32, k: f32, rho: f32) -> f32 {
    (1.0 - k) * (rho * fov_half.tan()).atan() + k * (rho * fov_half)
}

/// The view ray (+z is the view axis, +y up) through the window point `(dx, dy)` from its centre,
/// y down.
fn view_ray(p: &Reframe360, dx: f32, dy: f32) -> [f32; 3] {
    ray_through(p.fov_half, p.k, p.half[0].max(p.half[1]), dx, dy)
}

/// [`view_ray`] from the lens numbers alone, so the drag maths in [`aim`] uses the very same code.
/// `half` is the window's longer half side, in the same pixels as `dx` and `dy`.
fn ray_through(fov_half: f32, k: f32, half: f32, dx: f32, dy: f32) -> [f32; 3] {
    let r = dx.hypot(dy);
    let (s, c) = lens_angle(fov_half, k, r / half).sin_cos();
    if r > 0.0 { [s * dx / r, -s * dy / r, c] } else { [0.0, 0.0, 1.0] }
}

/// Bilinear sample at continuous pixel coordinates (centres at +0.5): wraps across the seam,
/// clamps at the poles.
fn sample_wrap(img: &Image, x: f32, y: f32) -> [f32; 4] {
    let (w, h) = (img.w as isize, img.h as isize);
    let fx = x - 0.5;
    let fy = (y - 0.5).clamp(0.0, (h - 1) as f32);
    let (x0, y0) = (fx.floor(), fy.floor());
    let (tx, ty) = (fx - x0, fy - y0);
    let (x0, y0) = (x0 as isize, y0 as isize);
    let g = |xx: isize, yy: isize| img.get(xx.rem_euclid(w) as usize, yy.clamp(0, h - 1) as usize);
    let (a, b, c, d) = (g(x0, y0), g(x0 + 1, y0), g(x0, y0 + 1), g(x0 + 1, y0 + 1));
    let mut o = [0.0; 4];
    for k in 0..4 {
        let top = a[k] + (b[k] - a[k]) * tx;
        let bot = c[k] + (d[k] - c[k]) * tx;
        o[k] = top + (bot - top) * ty;
    }
    o
}

/// The CPU reference. Pixels outside [`Reframe360::rect`] become transparent; an inactive or
/// non-finite effect leaves the picture exactly as it was.
pub fn apply(img: &mut Image, p: &Reframe360) {
    if !p.active || !p.is_finite() || img.w == 0 || img.h == 0 {
        return;
    }
    let (w, h) = (img.w, img.h);
    let mut out = Image::new(w, h);
    if out.w != w || out.h != h {
        return; // out of memory: leave the picture as it is
    }
    let [x0, x1, y0, y1] = p.rect.map(|v| v as usize);
    let (x1, y1) = (x1.min(w), y1.min(h));
    if x0 < x1 && y0 < y1 {
        let src: &Image = img;
        let (wf, hf) = (w as f32, h as f32);
        out.px.par_chunks_mut(w * 4).enumerate().skip(y0).take(y1 - y0).for_each(|(y, row)| {
            let dy = y as f32 + 0.5 - p.centre[1];
            for x in x0..x1 {
                let dx = x as f32 + 0.5 - p.centre[0];
                let v = view_ray(p, dx, dy);
                let d = [
                    p.rot[0][0] * v[0] + p.rot[0][1] * v[1] + p.rot[0][2] * v[2],
                    p.rot[1][0] * v[0] + p.rot[1][1] * v[1] + p.rot[1][2] * v[2],
                    p.rot[2][0] * v[0] + p.rot[2][1] * v[1] + p.rot[2][2] * v[2],
                ];
                let lon = d[0].atan2(d[2]);
                let lat = d[1].clamp(-1.0, 1.0).asin();
                row[x * 4..x * 4 + 4].copy_from_slice(&sample_wrap(src, (lon / TAU + 0.5) * wf, (0.5 - lat / PI) * hf));
            }
        });
    }
    *img = out;
}

#[cfg(test)]
mod tests;
