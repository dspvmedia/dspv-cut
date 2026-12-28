//! Time Remapping ramps in the picture, and their Motion Blur. The source paints every frame with
//! its own number, so a rendered value says which source frames it was made of.
use std::sync::{Arc, Mutex};

use filmcraft_media::generators::{Generator, GeneratorSource};
use filmcraft_media::{FrameRequest, MediaSource, SharedSource};
use filmcraft_project::{Label, MediaClip, MediaRef, Param, ParamValue, Project, SequenceSettings, TimeInterpolation, TrackItem, TrackKind};
use filmcraft_time::{FrameRate, TICKS_PER_SECOND, Tick, TimeRange};

use super::*;

const RATE: FrameRate = FrameRate::FPS_24;
/// The value one source frame adds to the picture.
const STEP: f32 = 1.0 / 1024.0;

struct Numbered {
    inner: GeneratorSource,
    asked: Mutex<Vec<i64>>,
}

impl MediaSource for Numbered {
    fn info(&self) -> &filmcraft_media::MediaInfo {
        self.inner.info()
    }
    fn video_frame(&self, req: FrameRequest) -> filmcraft_media::Result<Arc<filmcraft_frame::VideoFrame>> {
        let f = RATE.frame_at(req.time);
        self.asked.lock().unwrap().push(f);
        let v = f as f32 * STEP;
        Ok(Arc::new(filmcraft_frame::VideoFrame::rgba_f32(4, 4, [v, v, v, 1.0].repeat(16))))
    }
    fn audio(&self, start: i64, frames: usize, sample_rate: u32) -> filmcraft_media::Result<filmcraft_frame::AudioBuffer> {
        self.inner.audio(start, frames, sample_rate)
    }
}

struct Rig {
    project: Project,
    seq: ItemId,
    source: Arc<Numbered>,
    sources: SourceMap,
}

impl Rig {
    /// One clip playing `frames` sequence frames from source frame `first`, edited by `f`.
    fn new(first: i64, frames: i64, f: impl FnOnce(&mut TrackItem)) -> Rig {
        let mut project = Project::new("ramp");
        let len = Tick(40 * TICKS_PER_SECOND);
        let generator = Generator::ColorMatte { color: [0.0, 0.0, 0.0, 1.0] };
        let inner = GeneratorSource::new(generator.clone(), 4, 4, RATE, len);
        let clip = MediaClip {
            media: MediaRef::Generator(generator),
            info: inner.info().clone(),
            interpret: Default::default(),
            mark_in: None,
            mark_out: None,
            markers: vec![],
            offline: false,
            proxy: None,
            identity: None,
        };
        let item = project.add_item("numbered", Label::Iris, ItemKind::Media(Box::new(clip)), None);
        let settings = SequenceSettings { width: 4, height: 4, frame_rate: RATE, ..Default::default() };
        let seq = project.new_sequence("s", settings, 1, 0, None);
        let mut it = project.make_track_item(item, TrackKind::Video, Tick::ZERO, TimeRange::new(Tick::ZERO, RATE.tick_of(frames)), RATE).unwrap();
        it.source_in = RATE.tick_of(first);
        f(&mut it);
        project.sequence_mut(seq).unwrap().video_tracks[0].items.push(it);
        let source = Arc::new(Numbered { inner, asked: Mutex::default() });
        let mut sources = SourceMap::default();
        sources.0.insert(item, source.clone() as SharedSource);
        Rig { project, seq, source, sources }
    }
    fn clip(&self) -> &TrackItem {
        &self.project.sequence(self.seq).unwrap().video_tracks[0].items[0]
    }
    /// The (mean) source frame number the picture shows at sequence frame `k`, the same from the
    /// CPU renderer and from the plan the GPU draws.
    fn shows(&self, k: i64) -> f32 {
        let t = RATE.tick_of(k);
        let img = render_sequence(&self.project, self.seq, t, RenderOptions::default(), &self.sources);
        let planned = plan::execute_cpu(&plan::plan_frame(&self.project, self.seq, t, RenderOptions::default(), plan::DeviceCaps::ALL, &self.sources));
        assert!((img.px[0] - planned.px[0]).abs() < STEP / 100.0, "frame {k}: the plan shows another picture");
        img.px[0] / STEP
    }
    fn asked(&self, k: i64) -> Vec<i64> {
        self.source.asked.lock().unwrap().clear();
        render_sequence(&self.project, self.seq, RATE.tick_of(k), RenderOptions::default(), &self.sources);
        std::mem::take(&mut *self.source.asked.lock().unwrap())
    }
}

fn remap(it: &mut TrackItem) -> &mut filmcraft_project::EffectInstance {
    it.effect_mut("time_remap").unwrap()
}
fn blur(it: &mut TrackItem, degrees: f64) {
    remap(it).params.insert("motion_blur".into(), Param::new(ParamValue::Float(degrees)));
}
/// Speed keyframes at source frames, in percent.
fn ramp(it: &mut TrackItem, keys: &[(i64, f64)]) {
    for (f, v) in keys {
        remap(it).param_mut("speed").unwrap().put_keyframe(RATE.tick_of(*f), ParamValue::Float(*v));
    }
}
fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.02
}

#[test]
fn a_ramp_lands_on_the_frames_of_its_integral() {
    // speed rising evenly over the media from 100 % to 400 % across M frames: playing for y frames
    // reaches m = M/3 (e^(3y/M) - 1)
    let m = 240.0;
    let r = Rig::new(0, 100, |it| ramp(it, &[(0, 100.0), (240, 400.0)]));
    for k in 0..100 {
        let exact = m / 3.0 * ((3.0 * k as f64 / m).exp() - 1.0);
        let got = r.shows(k) as f64;
        // the frame on screen is the one playing at that time (either one when it is on the edge)
        assert!(got <= exact + 0.03 && got > exact - 1.03, "frame {k} shows {got}, the integral is at {exact}");
    }
}

#[test]
fn without_motion_blur_every_frame_is_one_source_frame() {
    let r = Rig::new(0, 60, |it| ramp(it, &[(0, 100.0), (60, 600.0)]));
    for k in 0..60 {
        assert_eq!(r.asked(k).len(), 1, "frame {k}");
    }
}

#[test]
fn motion_blur_averages_the_frames_the_shutter_passes() {
    // 400 %: a 360° shutter passes 4 source frames, 180° passes 2 and 270° passes 3
    for (angle, mean) in [(360.0, 1.5), (270.0, 1.0), (180.0, 0.5), (90.0, 0.0), (0.0, 0.0)] {
        let r = Rig::new(8, 20, |it| {
            it.speed = 4.0;
            blur(it, angle);
        });
        for k in [0, 1, 7] {
            let start = (8 + 4 * k) as f32;
            assert!(near(r.shows(k), start + mean), "{angle}° at frame {k}: {}", r.shows(k));
        }
    }
}

#[test]
fn normal_speed_stays_sharp_and_the_blur_grows_evenly_with_the_ramp() {
    let r = Rig::new(0, 110, |it| {
        ramp(it, &[(40, 100.0), (240, 600.0)]);
        blur(it, 180.0);
    });
    for k in 0..40 {
        assert!(near(r.shows(k), k as f32), "frame {k} plays at 100 % and must be untouched");
    }
    let clock = r.clip().source_clock();
    let spread: Vec<f32> = (40..90).map(|k| r.shows(k) - RATE.frame_at(clock.at(RATE.tick_of(k))) as f32).collect();
    for (i, got) in spread.iter().enumerate() {
        // y frames into the ramp the speed is e^(y/40) (5 more over 200 frames), here at the middle of
        // the frame; half of it is open, and the part past one frame pulls the mean along
        let open = ((i as f32 + 0.5) / 40.0).exp() / 2.0;
        let want = if open <= 1.0 { 0.0 } else { (open - 1.0) / open };
        assert!(near(*got, want), "{i} frames into the ramp: {got}, not {want}");
    }
    for w in spread.windows(2) {
        assert!(w[1] >= w[0] - 0.01 && w[1] - w[0] < 0.2, "the blur jumps: {spread:?}");
    }
}

#[test]
fn motion_blur_stays_inside_the_clip_forwards_and_reversed() {
    for reverse in [false, true] {
        let r = Rig::new(30, 10, |it| {
            it.speed = 5.0;
            it.reverse = reverse;
            blur(it, 360.0);
        });
        for k in 0..10 {
            let asked = r.asked(k);
            assert!(asked.iter().all(|f| (30..80).contains(f)), "reverse {reverse}, frame {k}: {asked:?}");
            // it opens on the frame the clip shows and runs the way the clip plays
            let first = RATE.frame_at(r.clip().source_time_at(RATE.tick_of(k)));
            let ahead = |f: i64| if reverse { first - f } else { f - first };
            assert!(asked.iter().all(|f| (0..5).contains(&ahead(*f))), "reverse {reverse}, frame {k} from {first}: {asked:?}");
            assert!(asked.len() > 1);
        }
    }
}

#[test]
fn an_extreme_speed_reads_a_bounded_number_of_frames() {
    let r = Rig::new(0, 8, |it| {
        it.speed = 100.0;
        blur(it, 360.0);
    });
    let asked = r.asked(2);
    assert!(asked.len() > 4 && asked.len() <= MAX_BLUR_FRAMES, "{asked:?}");
    // spread over the whole shutter, so the mean stays where the full average is
    assert!((r.shows(2) - 249.5).abs() < 4.0, "{}", r.shows(2));
}

#[test]
fn a_held_frame_and_a_switched_off_effect_are_not_blurred() {
    let held = Rig::new(0, 20, |it| {
        it.speed = 4.0;
        it.frame_hold = Some(RATE.tick_of(12));
        blur(it, 360.0);
    });
    assert!(near(held.shows(3), 12.0));
    let off = Rig::new(0, 20, |it| {
        it.speed = 4.0;
        blur(it, 360.0);
        remap(it).enabled = false;
    });
    assert!(near(off.shows(3), 12.0));
}

#[test]
fn motion_blur_replaces_frame_blending_only_where_it_acts() {
    let r = |speed: f64| {
        Rig::new(0, 20, move |it| {
            it.speed = speed;
            it.time_interpolation = TimeInterpolation::FrameBlending;
            blur(it, 180.0);
        })
    };
    // 50 %: the shutter passes a quarter of a frame, so slow motion still blends its in-betweens
    assert!(near(r(0.5).shows(3), 1.5), "{}", r(0.5).shows(3));
    assert!(near(r(4.0).shows(3), 12.5), "{}", r(4.0).shows(3));
}
