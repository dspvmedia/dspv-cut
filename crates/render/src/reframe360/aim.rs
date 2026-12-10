//! DSPV: pointer maths for aiming a 360 Reframe view by dragging in the Program monitor.
//!
//! "The picture follows the pointer": drag right and the scene moves right, so Pan goes down; drag
//! down and Tilt goes up. The method is exact, not a small-angle guess. The scene point under the
//! start of the drag is a fixed direction on the sphere, found with the effect's own lens
//! (`ray_through`) and rotation. The new Pan and Tilt are the ones that put that same direction under
//! the pointer's new position, with Roll left alone. The lens code is the effect's, so the drag and
//! the picture cannot drift apart. Nothing here panics: bad numbers give the start values back.

use super::{MAX_FOV, MIN_FOV, ray_through, rotation, wide_blend};

/// Current view. Angles in degrees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aim {
    pub pan: f64,
    pub tilt: f64,
    pub roll: f64,
    pub fov: f64,
}

/// Percent change of Field of View for one wheel notch.
const WHEEL_STEP: f64 = 0.04;

fn finite2(p: [f64; 2]) -> bool {
    p[0].is_finite() && p[1].is_finite()
}

/// `m * v`.
fn mul(m: &[[f32; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    let row = |i: usize| f64::from(m[i][0]) * v[0] + f64::from(m[i][1]) * v[1] + f64::from(m[i][2]) * v[2];
    [row(0), row(1), row(2)]
}

/// Turn a difference of angles into the short way round, `-180..=180`.
fn short_way(deg: f64) -> f64 {
    let d = deg.rem_euclid(360.0);
    if d > 180.0 { d - 360.0 } else { d }
}

/// The angle equal to `deg` (a whole number of turns away) that is nearest `near`.
fn nearest_turn(deg: f64, near: f64) -> f64 {
    near + short_way(deg - near)
}

/// [`drag_aim_near`] for the first frame of a drag: Pan is taken the short way round from
/// `start.pan`.
pub fn drag_aim(start: Aim, from: [f64; 2], to: [f64; 2], half: f64) -> (f64, f64) {
    drag_aim_near(start, from, to, half, start.pan)
}

/// The new Pan and Tilt, degrees, so that the scene point under `from` sits under `to`.
///
/// `from` and `to` are pointer positions in the view window, in window pixels, origin at its
/// centre, y down. `half` is half the window's longer side in the same pixels (what the effect
/// calls `half`). The point lands exactly under `to` unless that would need a Tilt past straight up
/// or down; then Tilt stops at 90 or -90. Pan is not wrapped: of the equal Pans a whole turn apart
/// it is the one nearest `near_pan`, the Pan this drag gave on the frame before (`start.pan` on the
/// first). So 175 dragged 20 degrees further is 195, and a drag that circles straight up or down
/// carries Pan on past half a turn from the press instead of jumping a whole turn back. A
/// non-finite `near_pan` counts as `start.pan`. Any other non-finite number, or a `half` that is
/// not positive, returns the start Pan and Tilt.
pub fn drag_aim_near(start: Aim, from: [f64; 2], to: [f64; 2], half: f64, near_pan: f64) -> (f64, f64) {
    let same = (start.pan, start.tilt);
    let numbers = [start.pan, start.tilt, start.roll, start.fov, half];
    if !numbers.iter().all(|v| v.is_finite()) || !finite2(from) || !finite2(to) || half <= 0.0 {
        return same;
    }
    // the same lens numbers `eval` hands to the effect
    let fov = start.fov.clamp(MIN_FOV, MAX_FOV);
    let fov_half = (fov / 2.0).to_radians() as f32;
    let k = wide_blend(fov);
    let ray = |p: [f64; 2]| {
        let r = ray_through(fov_half, k, half as f32, p[0] as f32, p[1] as f32);
        [f64::from(r[0]), f64::from(r[1]), f64::from(r[2])]
    };

    // the scene direction under the pointer when the drag starts
    let d = mul(&rotation(start.pan, start.tilt, start.roll), ray(from));
    // the view direction under the pointer now, with Roll applied (the part of R right of Ry * Rx)
    let u = mul(&rotation(0.0, 0.0, start.roll), ray(to));
    if !d.iter().chain(u.iter()).all(|v| v.is_finite()) {
        return same;
    }

    // Tilt: the y of Rx(tilt) * u is  u.y * cos(tilt) + u.z * sin(tilt),  and Pan cannot change y,
    // so it must equal d.y.
    let amp = u[1].hypot(u[2]);
    if amp < 1e-12 {
        return same;
    }
    let phase = u[2].atan2(u[1]);
    let spread = (d[1] / amp).clamp(-1.0, 1.0).acos();
    // two solutions; keep those inside -90..=90 and take the one nearest the current Tilt. Only when
    // neither is in range (the view cannot get there) clamp, to the nearer pole.
    let roots = [phase + spread, phase - spread].map(|t| short_way(t.to_degrees()));
    let nearest = |list: &mut dyn Iterator<Item = f64>| list.min_by(|a, b| (a - start.tilt).abs().total_cmp(&(b - start.tilt).abs()));
    let tilt = nearest(&mut roots.into_iter().filter(|t| (-90.0..=90.0).contains(t)))
        .or_else(|| nearest(&mut roots.into_iter()).map(|t| t.clamp(-90.0, 90.0)))
        .unwrap_or(start.tilt);

    // Pan: Ry(pan) turns the heading of (x, z) by `pan`, so it is the heading of d minus the heading
    // of Rx(tilt) * u.
    let (st, ct) = tilt.to_radians().sin_cos();
    let (x, z) = (u[0], -st * u[1] + ct * u[2]);
    let wanted = (d[0].atan2(d[2]) - x.atan2(z)).to_degrees();
    let pan = nearest_turn(wanted, if near_pan.is_finite() { near_pan } else { start.pan });
    if pan.is_finite() { (pan, tilt) } else { same }
}

/// [`drag_roll_near`] for the first frame of a drag: the sweep takes the short way round.
pub fn drag_roll(start_roll: f64, from: [f64; 2], to: [f64; 2]) -> f64 {
    drag_roll_near(start_roll, from, to, start_roll)
}

/// Roll for an Option-drag: the start Roll plus the angle the pointer swept around the window's
/// centre, degrees, clockwise positive (the window's y points down). Of the equal Rolls a whole
/// turn apart it is the one nearest `near_roll`, the Roll this drag gave on the frame before
/// (`start_roll` on the first), so a drag can go on round past half a turn and more. A pointer on
/// the centre has no direction, and a non-finite number is no pointer: both return `near_roll`
/// (`start_roll` when that is not finite either, or when `start_roll` itself is not finite).
pub fn drag_roll_near(start_roll: f64, from: [f64; 2], to: [f64; 2], near_roll: f64) -> f64 {
    const ON_CENTRE: f64 = 1e-9;
    if !start_roll.is_finite() {
        return start_roll;
    }
    let near = if near_roll.is_finite() { near_roll } else { start_roll };
    if !finite2(from) || !finite2(to) {
        return near;
    }
    if from[0].hypot(from[1]) < ON_CENTRE || to[0].hypot(to[1]) < ON_CENTRE {
        return near;
    }
    let sweep = (to[1].atan2(to[0]) - from[1].atan2(from[0])).to_degrees();
    nearest_turn(start_roll + sweep, near)
}

/// Field of View after `notches` wheel notches, 4 percent a notch, clamped to 30..=150 degrees.
/// Positive notches zoom in (a smaller angle). A non-finite `notches` returns `fov` unchanged
/// (a non-finite `fov` is returned as it came).
pub fn wheel_fov(fov: f64, notches: f64) -> f64 {
    if !fov.is_finite() || !notches.is_finite() {
        return fov;
    }
    (fov * (1.0 - WHEEL_STEP).powf(notches)).clamp(MIN_FOV, MAX_FOV)
}

#[cfg(test)]
mod tests;
