//! AnimGraph2 skeletons, clips, graphs, and variations (`.vnmskel_c`, `.vnmclip_c`,
//! `.vnmgraph_c`, `.vnmvar_c`) as compiled resources or raw KV3 trees, plus pose sampling and
//! clip conversion against a paired skeleton. No input panics.
#![no_main]

use heatel::anim::{NmClip, NmGraph, NmSkeleton, NmVariation};
use heatel::fuzzing::files;
use heatel::{Budget, Resource, kv3};
use libfuzzer_sys::fuzz_target;

fn exercise_value(value: &kv3::Value, budget: &mut Budget) -> (Option<NmSkeleton>, Option<NmClip>) {
    let skeleton = NmSkeleton::from_data(value, budget).ok();
    let clip = NmClip::from_data(value, budget).ok();
    if let Some(clip) = &clip {
        for track in 0..clip.tracks.len().min(8) {
            for frame in [
                0,
                clip.num_frames / 2,
                clip.num_frames.saturating_sub(1),
                clip.num_frames,
            ] {
                let _ = clip.sample_track(track, frame);
            }
        }
        let _ = clip.sample_track(clip.tracks.len(), 0);
    }
    let _ = NmGraph::from_data(value, budget);
    let _ = NmVariation::from_data(value, budget);
    (skeleton, clip)
}

fn exercise_bytes(bytes: &[u8], budget: &mut Budget) -> (Option<NmSkeleton>, Option<NmClip>) {
    if let Ok(resource) = Resource::parse(bytes) {
        let skeleton = NmSkeleton::read(&resource, budget).ok();
        let clip = NmClip::read(&resource, budget).ok();
        if let Some(clip) = &clip {
            for track in 0..clip.tracks.len().min(8) {
                for frame in [0, clip.num_frames.saturating_sub(1), clip.num_frames] {
                    let _ = clip.sample_track(track, frame);
                }
            }
        }
        let _ = NmGraph::read(&resource, budget);
        let _ = NmVariation::read(&resource, budget);
        return (skeleton, clip);
    }
    if let Ok(doc) = kv3::decode_in(bytes, budget) {
        return exercise_value(&doc.root, budget);
    }
    if let Ok(doc) = kv3::parse_text_in(bytes, budget) {
        return exercise_value(&doc.root, budget);
    }
    (None, None)
}

fuzz_target!(|data: &[u8]| {
    let mut budget = Budget::new(8 << 20);
    let parts = files::split(data);
    let mut skeleton = None;
    let mut clip = None;
    for bytes in std::iter::once(data).chain(parts.iter().map(|(_, bytes)| *bytes).take(4)) {
        let (s, c) = exercise_bytes(bytes, &mut budget);
        if skeleton.is_none() {
            skeleton = s;
        }
        if clip.is_none() {
            clip = c;
        }
    }
    if let (Some(clip), Some(skeleton)) = (clip, skeleton) {
        let _ = clip.to_clip("fuzz", &skeleton, &mut budget);
    }
});
