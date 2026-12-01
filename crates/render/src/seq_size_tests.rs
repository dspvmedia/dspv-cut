//! The sequence's frame size reaches every effect (`FxCtx::seq_size`): on the CPU path, in the GPU
//! plan and on adjustment layers, always at full resolution whatever the preview scale.
//!
//! No effect reads the size yet, so the tests watch what effect evaluation is handed
//! ([`crate::effects::SEEN_SEQ_SIZES`]). Each case uses a frame size no other test uses, so
//! tests running side by side cannot satisfy each other's check.

use super::*;
use filmcraft_media::generators::GeneratorSource;
use filmcraft_media::{Generator, MediaSource};
use filmcraft_project::{ClipId, Label, MediaClip, MediaRef, SequenceSettings, TrackKind, find_effect};
use filmcraft_time::{FrameRate, TICKS_PER_SECOND, TimeRange};

const R: FrameRate = FrameRate::FPS_24;

fn seen(size: (u32, u32)) -> bool {
    crate::effects::SEEN_SEQ_SIZES.lock().unwrap_or_else(std::sync::PoisonError::into_inner).contains(&size)
}

fn place(p: &mut Project, seq: ItemId, item: ItemId, track: usize) -> ClipId {
    let mut ti = p.make_track_item(item, TrackKind::Video, Tick::ZERO, TimeRange::new(Tick::ZERO, R.tick_of(48)), R).unwrap();
    ti.scale_to_frame = true;
    let id = ti.id;
    let s = p.sequence_mut(seq).unwrap();
    s.video_tracks[track].items.push(ti);
    s.video_tracks[track].sort();
    id
}

/// A sequence of `size` holding one small colour matte on V1, plus an adjustment layer on V2 when asked.
/// Both carry one effect (`invert`, which the GPU plan can take).
fn project(size: (u32, u32), adjustment: bool) -> (Project, ItemId, SourceMap) {
    let mut p = Project::new("seq-size");
    let mut map = SourceMap::default();
    let g = GeneratorSource::new(Generator::ColorMatte { color: [1.0, 0.0, 0.0, 1.0] }, 64, 36, R, Tick(10 * TICKS_PER_SECOND));
    let info = g.info().clone();
    let generator = g.generator.clone();
    let media = p.add_item(
        &info.name.clone(),
        Label::Iris,
        ItemKind::Media(Box::new(MediaClip {
            media: MediaRef::Generator(generator),
            info,
            interpret: Default::default(),
            mark_in: None,
            mark_out: None,
            markers: vec![],
            offline: false,
            proxy: None,
            identity: None,
        })),
        None,
    );
    map.0.insert(media, Arc::new(g) as SharedSource);
    let seq = p.new_sequence("s", SequenceSettings { width: size.0, height: size.1, frame_rate: R, ..Default::default() }, 2, 0, None);
    let with_effect = |p: &mut Project, item: ItemId, track: usize| {
        let c = place(p, seq, item, track);
        let it = p.sequence_mut(seq).unwrap().find_item_mut(c).unwrap().1;
        let pos = it.effects.iter().position(|e| e.def().is_some_and(|d| d.intrinsic)).unwrap_or(it.effects.len());
        it.effects.insert(pos, find_effect("invert").unwrap().instance());
    };
    with_effect(&mut p, media, 0);
    if adjustment {
        let a = p.add_item("Adjustment Layer", Label::Lavender, ItemKind::AdjustmentLayer { width: 64, height: 36, rate: R, duration: R.tick_of(48) }, None);
        with_effect(&mut p, a, 1);
    }
    (p, seq, map)
}

#[test]
fn cpu_and_gpu_plan_give_effects_the_same_sequence_size() {
    // a preview at an eighth of the size still reports the full-resolution frame
    let opts = RenderOptions { scale: 0.125, ..Default::default() };
    let t = R.tick_of(12);

    // the CPU path (`item_layer`)
    let (p, seq, map) = project((1080, 1920), false);
    assert!(!seen((1080, 1920)));
    render_sequence(&p, seq, t, opts, &map);
    assert!(seen((1080, 1920)), "item_layer hands the effect the sequence size");

    // the GPU plan (`plan_frame`)
    let (p, seq, map) = project((1082, 1922), false);
    assert!(!seen((1082, 1922)));
    let plan = plan::plan_frame(&p, seq, t, opts, &map);
    assert!(matches!(plan, plan::FramePlan::Layers { .. }), "the clip stays on the GPU path, so the plan builds the effect context");
    assert!(seen((1082, 1922)), "plan_frame hands the effect the sequence size");
}

#[test]
fn an_adjustment_layer_gets_the_sequence_size_too() {
    let opts = RenderOptions { scale: 0.125, ..Default::default() };
    let (p, seq, map) = project((1084, 1924), true);
    // the clip on V1 and the adjustment layer on V2 both evaluate effects: two sizes would show as a miss here
    render_sequence(&p, seq, R.tick_of(12), opts, &map);
    let hits = crate::effects::SEEN_SEQ_SIZES.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter().filter(|s| **s == (1084, 1924)).count();
    assert!(hits >= 2, "clip and adjustment layer both saw the size, got {hits}");
}
