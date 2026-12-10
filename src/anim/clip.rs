//! The clips of a model, sampled per frame into glTF keyframes. Embedded models link their
//! ANIM, AGRP and ASEQ blocks through CTRL. Older models can link standalone animation groups
//! and animations.

use std::collections::{HashMap, HashSet};

use super::segment::{Attribute, BonePose, Segment};
use crate::budget::Budget as MemBudget;
use crate::coords::{bone_to_gltf, finite, max_ordered, multiply, rotate};
use crate::error::{Error, Result, malformed};
use crate::kv3::{self, Value};
use crate::model::{SourceBone, bone_indices, floats, source_skeleton};
use crate::resource::Resource;

/// Most bone-frames one call decodes (each becomes up to three keyframes); the largest
/// model we know (a destruction animation) takes 41 k.
const MAX_BONE_FRAMES: usize = 1 << 21;
/// Most frames one clip may claim, even on a skeleton with no bones.
const MAX_FRAMES: usize = 1 << 20;
/// Most element reads, frame-block visits and segment bones one call goes through.
const MAX_WORK: usize = 1 << 28;
/// Most bone entries the decode key's channels may take (four channels of 150 bones here).
const MAX_REMAP: usize = 1 << 20;
/// Total group and animation links visited when resolving a model's requested clips.
const MAX_ANIMATION_LINKS: usize = 1 << 14;
/// Frame rates outside this are not a clip's (zero or less plays at one frame a second).
const MAX_FPS: f32 = 10_000.0;
const MIN_FPS: f32 = 1e-3;

/// An animation clip on a model's skeleton in glTF coordinates.
pub struct Clip {
    /// The clip's name in the model (`attack`, `idle`).
    pub name: String,
    /// Bone tracks in skeleton order and named morph-controller tracks.
    pub tracks: ClipTracks,
}

/// Decoded interchange channels. Indexing and iteration over the bone slice follow skeleton order.
#[derive(Default)]
pub struct ClipTracks {
    /// One local transform track per bone.
    pub bones: Vec<Track>,
    /// Controller channels in the decode key's order.
    pub morphs: Vec<MorphTrack>,
}

impl std::ops::Deref for ClipTracks {
    type Target = Vec<Track>;

    fn deref(&self) -> &Vec<Track> {
        &self.bones
    }
}

impl std::ops::DerefMut for ClipTracks {
    fn deref_mut(&mut self) -> &mut Vec<Track> {
        &mut self.bones
    }
}

impl From<Vec<Track>> for ClipTracks {
    fn from(bones: Vec<Track>) -> Self {
        Self {
            bones,
            morphs: Vec::new(),
        }
    }
}

impl FromIterator<Track> for ClipTracks {
    fn from_iter<I: IntoIterator<Item = Track>>(iter: I) -> Self {
        Vec::from_iter(iter).into()
    }
}

impl<'a> IntoIterator for &'a ClipTracks {
    type Item = &'a Track;
    type IntoIter = std::slice::Iter<'a, Track>;

    fn into_iter(self) -> Self::IntoIter {
        self.bones.iter()
    }
}

impl<'a> IntoIterator for &'a mut ClipTracks {
    type Item = &'a mut Track;
    type IntoIter = std::slice::IterMut<'a, Track>;

    fn into_iter(self) -> Self::IntoIter {
        self.bones.iter_mut()
    }
}

impl IntoIterator for ClipTracks {
    type Item = Track;
    type IntoIter = std::vec::IntoIter<Track>;

    fn into_iter(self) -> Self::IntoIter {
        self.bones.into_iter()
    }
}

/// A bone's keyframes in the coordinate frame of its reader. A run of equal samples
/// keeps both endpoints, including the clip's final frame when a pose holds to the end.
pub struct Track {
    /// Rotations as `[x, y, z, w]` quaternions.
    pub rotation: Keys<4>,
    /// Translations.
    pub translation: Keys<3>,
    /// Scales.
    pub scale: Keys<3>,
}

/// Keyframes of one channel: a time and an `N`-component value each.
#[derive(Default)]
pub struct Keys<const N: usize> {
    /// Seconds, increasing.
    pub times: Vec<f32>,
    /// One value per time.
    pub values: Vec<[f32; N]>,
}

/// Tracks decoded from an ANIM clip without applying a sequence's blend rules.
pub struct SourceTracks {
    /// Source-space tracks in model skeleton order, using inches and XYZW quaternions.
    /// Empty channels have no authored samples.
    pub bones: Vec<Track>,
    /// Authored morph-controller tracks.
    pub morphs: Vec<MorphTrack>,
    /// Authored root-motion segments, separate from the bone tracks.
    pub movements: Vec<RootMovement>,
}

/// Keyframes for a named morph controller.
pub struct MorphTrack {
    /// Controller name from the animation group's decode key.
    pub name: String,
    /// The controller's scalar keyframes.
    pub keys: Keys<1>,
}

impl Clip {
    /// The time of its last keyframe.
    pub fn duration(&self) -> f32 {
        self.tracks
            .iter()
            .flat_map(|track| {
                [
                    &track.rotation.times,
                    &track.translation.times,
                    &track.scale.times,
                ]
            })
            .chain(self.tracks.morphs.iter().map(|track| &track.keys.times))
            .filter_map(|times| times.last().copied().filter(|time| !time.is_nan()))
            .fold(0.0, max_ordered)
    }
}

/// The clips called `names` of the model `resource`, in the order the model lists them (its
/// sequences, then the animations no sequence names). Legacy sequence deltas are composed over
/// the bind pose. Raw AnimGraph additive clips require a graph-selected base pose and remain
/// available as original channels through [`super::AnimationSet::decode_clip`].
pub fn read_clips(resource: &Resource, names: &[&str]) -> Result<Vec<Clip>> {
    read_clips_in_place(resource, names, &[])
}

/// Reads clips with selected activities in place. Only the explicit movement trajectory
/// is omitted; the authored bone pose, including root sway and vertical motion, is retained.
pub fn read_clips_in_place(
    resource: &Resource,
    names: &[&str],
    activities: &[&str],
) -> Result<Vec<Clip>> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let mut mem_budget = MemBudget::named("animation");
    let ctrl = resource
        .kv3_in(b"CTRL", &mut mem_budget)
        .ok_or_else(|| malformed("animation", "no CTRL"))??
        .root;
    if ctrl.get("embedded_animation").is_none() {
        return Ok(Vec::new());
    }
    let data = resource
        .data_in(&mut mem_budget)
        .ok_or_else(|| malformed("animation", "no DATA"))??;
    read_clips_with_ctrl(
        resource,
        &data,
        &ctrl,
        names,
        activities,
        &mut mem_budget,
        None,
    )
}

type AnimationLoader<'a> = dyn FnMut(&str, &mut MemBudget) -> Result<Vec<u8>> + 'a;

/// Like [`read_clips_in_place`], reusing already-decoded `DATA` and `CTRL` blocks and charging
/// animation blocks and optional linked resources to `mem_budget`.
pub(crate) fn read_clips_with_ctrl(
    resource: &Resource,
    data: &Value,
    ctrl: &Value,
    names: &[&str],
    activities: &[&str],
    mem_budget: &mut MemBudget,
    load: Option<&mut AnimationLoader<'_>>,
) -> Result<Vec<Clip>> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let embedded = ctrl.get("embedded_animation");
    let groups = load
        .as_ref()
        .map_or(&[][..], |_| data.array("m_refAnimGroups"));
    let ag2_refs = load
        .as_ref()
        .map_or(&[][..], |_| data.array("m_animGraph2Refs"));
    if embedded.is_none() && groups.is_empty() && ag2_refs.is_empty() {
        return Ok(Vec::new());
    }
    let bones = source_skeleton(data, mem_budget)?;
    let mut selection = ClipSelection {
        names,
        activities,
        clips: Vec::new(),
        work: Budget::new(),
    };
    if let Some(embedded) = embedded {
        let group = block(resource, embedded, "group_data_block", mem_budget)?
            .ok_or_else(|| malformed("animation", "no group block"))?;
        let anim = block(resource, embedded, "anim_data_block", mem_budget)?
            .ok_or_else(|| malformed("animation", "no animation block"))?;
        let sequences = block(resource, embedded, "seqgroup_data_block", mem_budget)?;
        selection.append(&anim, &group, sequences.as_ref(), &bones, mem_budget)?;
    }
    if let Some(load) = load {
        selection.read_groups(groups, &bones, load, mem_budget)?;
        if !ag2_refs.is_empty() {
            selection.read_animgraph2(ag2_refs, &bones, load, mem_budget)?;
        }
    }
    Ok(selection.clips)
}

struct ClipSelection<'a> {
    names: &'a [&'a str],
    activities: &'a [&'a str],
    clips: Vec<Clip>,
    work: Budget,
}

impl ClipSelection<'_> {
    fn append(
        &mut self,
        animation: &Value,
        group: &Value,
        sequences: Option<&Value>,
        bones: &[SourceBone],
        memory: &mut MemBudget,
    ) -> Result<()> {
        let descs = animation.array("m_animArray");
        if descs.is_empty() {
            return Ok(());
        }
        let mut decoder = Decoder::new_in(animation, group, bones, true, memory)?;
        decoder.budget = self.work;
        for (name, desc, sequence) in listing(sequences, descs, memory)? {
            Budget::spend(
                &mut decoder.budget.work,
                self.names.len().saturating_add(self.clips.len()),
                "clip selection",
            )?;
            if !self.names.contains(&name)
                || self.clips.iter().any(|c| c.name == name)
                || (sequence.is_none() && anim_flag(desc, "m_bAnimGraphAdditive"))
            {
                continue;
            }
            let in_place = in_place_for(
                self.activities,
                sequence.unwrap_or(desc).get("m_activityArray"),
                &mut decoder.budget,
            )?;
            memory.slots::<Clip>(1)?;
            let name = memory.copy(name)?;
            let decoded = decoder.decode(
                desc,
                Output::Gltf {
                    trajectory: !in_place,
                    delta: is_additive(desc, sequence),
                },
                memory,
            )?;
            self.clips.push(Clip {
                name,
                tracks: ClipTracks {
                    bones: decoded.bones,
                    morphs: decoded.morphs,
                },
            });
        }
        self.work = decoder.budget;
        Ok(())
    }

    fn read_groups(
        &mut self,
        links: &[Value],
        bones: &[SourceBone],
        load: &mut AnimationLoader<'_>,
        memory: &mut MemBudget,
    ) -> Result<()> {
        let mut links_left = MAX_ANIMATION_LINKS;
        Budget::spend(&mut links_left, links.len(), "animation links")?;
        for group_path in links
            .iter()
            .filter_map(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            let Some(bytes) = read_link(group_path, load, memory)? else {
                continue;
            };
            let resource = Resource::parse_in(&bytes, memory)?;
            let group = animation_data(&resource, memory)?;
            if let Some(block) = resource.kv3_in(b"ANIM", memory) {
                self.append(&block?.root, &group, None, bones, memory)?;
                continue;
            }
            let links = group.array("m_localHAnimArray");
            Budget::spend(&mut links_left, links.len(), "animation links")?;
            for anim_path in links
                .iter()
                .filter_map(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                let Some(bytes) = read_link(anim_path, load, memory)? else {
                    continue;
                };
                let resource = Resource::parse_in(&bytes, memory)?;
                let animation = animation_data(&resource, memory)?;
                self.append(&animation, &group, None, bones, memory)?;
            }
        }
        Ok(())
    }

    fn read_animgraph2(
        &mut self,
        graph_refs: &[Value],
        bones: &[SourceBone],
        load: &mut AnimationLoader<'_>,
        memory: &mut MemBudget,
    ) -> Result<()> {
        use super::nm::{NmClip, NmGraph, NmSkeleton};

        let mut links_left = MAX_ANIMATION_LINKS;
        Budget::spend(&mut links_left, graph_refs.len(), "animgraph2 links")?;
        let mut skeletons: HashMap<String, NmSkeleton> = HashMap::new();
        for entry in graph_refs {
            let Some(graph_path) = entry.str_field("m_hGraph").filter(|s| !s.is_empty()) else {
                continue;
            };
            let Some(bytes) = read_link(graph_path, load, memory)? else {
                continue;
            };
            let resource = Resource::parse_in(&bytes, memory)?;
            let graph = NmGraph::read(&resource, memory)?;
            Budget::spend(&mut links_left, graph.resources.len(), "animgraph2 clips")?;
            for res_path in &graph.resources {
                let Some(full_name) = res_path
                    .strip_suffix(".vnmclip")
                    .or_else(|| res_path.strip_suffix(".vnmclip_c"))
                else {
                    continue;
                };
                let stem = full_name.rsplit('/').next().unwrap_or(full_name);
                let Some(clip_name) = [full_name, stem]
                    .into_iter()
                    .find(|n| self.names.contains(n))
                else {
                    continue;
                };
                if self.clips.iter().any(|c| c.name == clip_name) {
                    continue;
                }
                let Some(clip_bytes) = read_link(res_path, load, memory)? else {
                    continue;
                };
                let clip_res = Resource::parse_in(&clip_bytes, memory)?;
                let nm_clip = NmClip::read(&clip_res, memory)?;
                if nm_clip.is_additive {
                    continue;
                }
                let skel_path = if nm_clip.skeleton.is_empty() {
                    graph.skeleton.as_str()
                } else {
                    nm_clip.skeleton.as_str()
                };
                if skel_path.is_empty() {
                    continue;
                }
                let skel = if let Some(skel) = skeletons.get(skel_path) {
                    skel
                } else {
                    let Some(skel_bytes) = read_link(skel_path, load, memory)? else {
                        continue;
                    };
                    let skel_res = Resource::parse_in(&skel_bytes, memory)?;
                    let skel = NmSkeleton::read(&skel_res, memory)?;
                    skeletons.entry(skel_path.to_owned()).or_insert(skel)
                };
                self.clips
                    .push(nm_clip.decode_for_skeleton(clip_name, skel, bones, memory)?);
            }
        }
        Ok(())
    }
}

fn read_link(
    path: &str,
    load: &mut AnimationLoader<'_>,
    memory: &mut MemBudget,
) -> Result<Option<Vec<u8>>> {
    let compiled;
    let path = if path.ends_with("_c") || path.ends_with("_C") {
        path
    } else {
        memory.string_of(path.len().saturating_add(2))?;
        compiled = format!("{path}_c");
        &compiled
    };
    match load(path, memory) {
        // A partial mount can omit unrelated clips. If a listed member's backing archive
        // is missing, its I/O error names the archive and is propagated.
        Err(Error::NotFound(missing)) if missing == path => Ok(None),
        result => result.map(Some),
    }
}

fn animation_data(resource: &Resource, memory: &mut MemBudget) -> Result<Value> {
    resource
        .data_in(memory)
        .ok_or_else(|| malformed("animation", "no DATA"))?
}

fn is_additive(desc: &Value, sequence: Option<&Value>) -> bool {
    anim_flag(desc, "m_bDelta")
        || anim_flag(desc, "m_bAnimGraphAdditive")
        || sequence.is_some_and(|seq| anim_flag(seq, "m_bLegacyDelta"))
}

fn anim_flag(value: &Value, key: &str) -> bool {
    value
        .get("m_flags")
        .and_then(|flags| flags.get(key))
        .and_then(Value::as_bool)
        == Some(true)
}

fn in_place_for(activities: &[&str], entries: Option<&Value>, budget: &mut Budget) -> Result<bool> {
    if activities.is_empty() {
        return Ok(false);
    }
    let names = entries.map_or(&[][..], Value::slice);
    Budget::spend(&mut budget.work, names.len(), "activity entries")?;
    if !names
        .iter()
        .filter_map(|entry| entry.get("m_name")?.as_str())
        .any(|name| name.starts_with("ACT_") && activities.contains(&name))
    {
        return Ok(false);
    }
    super::sequence::check_activity_count(names)?;
    Ok(true)
}

#[cfg(test)]
mod in_place_tests {
    use super::*;

    fn entries(name: &str) -> Value {
        Value::Array(
            (0..65)
                .map(|_| {
                    let mut object = crate::kv3::Object::with_capacity(1);
                    object.push("m_name".into(), Value::String(name.into()));
                    Value::Object(object)
                })
                .collect(),
        )
    }

    #[test]
    fn morph_decode_buffers_and_names_refuse_a_tight_memory_budget() {
        let group = Value::object([(
            "m_decodeKey",
            Value::object([(
                "m_dataChannelArray",
                Value::from_array([Value::object([
                    ("m_szVariableName", Value::from("data")),
                    ("m_szChannelClass", Value::from("MorphChannel")),
                    ("m_szElementNameArray", Value::from(["smile"])),
                    ("m_nElementIndexArray", Value::from([0])),
                ])]),
            )]),
        )]);
        let animation = Value::Null;
        let desc = Value::object([("m_pData", Value::object([("m_nFrames", 0)]))]);
        let mut decoder = Decoder::new(&animation, &group, &[], true).unwrap();
        assert_eq!(decoder.morph_names, ["smile"]);
        let buffers =
            size_of::<Option<f32>>() + size_of::<KeyWriter<1>>() + size_of::<MorphTrack>();
        let required = buffers + "smile".len() + 16;
        for (limit, charge) in [
            (0, size_of::<Option<f32>>()),
            (size_of::<Option<f32>>(), size_of::<KeyWriter<1>>()),
            (buffers - 1, size_of::<MorphTrack>()),
            (buffers, "smile".len() + 16),
            (required - 1, "smile".len() + 16),
        ] {
            let mut memory = MemBudget::new(limit);
            let error = match decoder.source_tracks(&desc, &mut memory) {
                Err(error) => error,
                Ok(_) => panic!("morph buffers exceeded their memory budget"),
            };
            assert_eq!(
                error.to_string(),
                format!("reading: takes {charge} bytes more than it may")
            );
        }
        let mut memory = MemBudget::new(required);
        let tracks = decoder.source_tracks(&desc, &mut memory).unwrap();
        assert!(tracks.morphs.is_empty());
        assert_eq!(memory.spent(), required);
    }

    #[test]
    fn sequence_deltas_compose_authored_channels_over_the_bind_pose() {
        let bone = SourceBone {
            name: "rotor".into(),
            flags: 0,
            parent: None,
            position: [2.0, 3.0, 4.0],
            rotation: [0.0, 0.0, 1.0, 0.0],
            scale: 2.0,
        };
        let mut delta = BonePose {
            position: [3.0, 2.0, 1.0],
            rotation: [1.0, 0.0, 0.0, 0.0],
            scale: 1.25,
            authored: Attribute::Angle.bit(),
        };
        let pose = over_bind(&bone, &delta);
        assert_eq!(pose.position, bone.position);
        assert_eq!(pose.scale, bone.scale);
        assert_eq!(pose.rotation, [0.0, 1.0, 0.0, 0.0]);
        delta.authored |= Attribute::Position.bit() | Attribute::Scale.bit();
        let pose = over_bind(&bone, &delta);
        assert_eq!(pose.position, [5.0, 5.0, 5.0]);
        assert_eq!(pose.scale, 2.25);
    }

    #[test]
    fn a_gltf_trajectory_keeps_child_transforms_local() {
        let pose = BonePose {
            position: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: 1.0,
            authored: 0,
        };
        let output = Output::Gltf {
            trajectory: true,
            delta: false,
        };
        let motion = Some(([10.0, 0.0, 0.0], 90.0));
        let mut child = TrackWriter::default();
        child
            .submit(0.0, 0.0, &pose, false, motion, output)
            .unwrap();
        let track = child.finish(0.0);
        assert_eq!(track.translation.values, [pose.position]);
        assert_eq!(track.rotation.values, [pose.rotation]);
    }

    #[test]
    fn unopted_activities_do_not_reject_a_clip_with_many_activity_entries() {
        let mut budget = Budget {
            bone_frames: MAX_BONE_FRAMES,
            work: MAX_WORK,
        };
        assert!(
            !in_place_for(
                &["ACT_DOTA_RUN"],
                Some(&entries("ACT_DOTA_IDLE")),
                &mut budget
            )
            .unwrap()
        );
    }

    #[test]
    fn opted_activities_keep_the_activity_entry_bound() {
        let mut budget = Budget {
            bone_frames: MAX_BONE_FRAMES,
            work: MAX_WORK,
        };
        assert!(
            in_place_for(
                &["ACT_DOTA_RUN"],
                Some(&entries("ACT_DOTA_RUN")),
                &mut budget
            )
            .is_err()
        );
    }
}

/// The KV3 block `CTRL.embedded_animation.<key>` addresses; none for an index of zero or less.
pub(super) fn block(
    resource: &Resource,
    embedded: &Value,
    key: &str,
    budget: &mut MemBudget,
) -> Result<Option<Value>> {
    let Some(block) = embedded
        .usize_field(key)
        .filter(|&i| i > 0)
        .and_then(|i| resource.blocks().get(i))
    else {
        return Ok(None);
    };
    Ok(Some(kv3::decode_in(resource.bytes(block)?, budget)?.root))
}

/// A decode-key channel: what it animates (`None`: nothing a skeleton shows) and, per bone,
/// the bone's element id in it.
struct Channel {
    attribute: Option<Attribute>,
    remap: Vec<Option<i64>>,
}

/// The decode key's channels; elements find their bone by name, ignoring case.
fn channels<'a>(
    key: Option<&'a Value>,
    bones: &[SourceBone],
    morph_names: Option<&mut Vec<&'a str>>,
    memory: &mut MemBudget,
) -> Result<Vec<Channel>> {
    let key = key.ok_or_else(|| malformed("animation", "no decode key"))?;
    let raw_channels = key.array("m_dataChannelArray");
    if raw_channels.len().saturating_mul(bones.len().max(1)) > MAX_REMAP {
        return Err(malformed(
            "animation",
            format!("{} channels of {} bones", raw_channels.len(), bones.len()),
        ));
    }
    memory.slots::<Channel>(raw_channels.len())?;
    memory.slots::<(String, usize)>(bones.len().saturating_mul(2))?;
    for bone in bones {
        memory.string_of(bone.name.len().saturating_mul(3))?;
    }
    let by_name = bone_indices(bones);
    let mut out = Vec::with_capacity(raw_channels.len());
    let mut morph_names = morph_names;
    let mut morph_budget = MAX_REMAP;
    for channel in raw_channels {
        let attribute = channel
            .str_field("m_szVariableName")
            .and_then(Attribute::from_name);
        let names = channel.array("m_szElementNameArray");
        let ids = channel.array("m_nElementIndexArray");
        let remap = match attribute {
            Some(Attribute::Data)
                if channel.str_field("m_szChannelClass") == Some("MorphChannel") =>
            {
                match &mut morph_names {
                    Some(morph_names) => {
                        morph_remap(names, ids, morph_names, &mut morph_budget, memory)?
                    }
                    None => Vec::new(),
                }
            }
            Some(Attribute::Position | Attribute::Angle | Attribute::Scale) => {
                memory.slots::<Option<i64>>(bones.len())?;
                let mut remap = vec![None; bones.len()];
                for (name, id) in names.iter().zip(ids) {
                    let Some(name) = name.as_str() else {
                        continue;
                    };
                    memory.check_peak(name.len().saturating_mul(3))?;
                    if let Some(&bone) = by_name.get(&name.to_lowercase()) {
                        remap[bone] = id.as_i64();
                    }
                }
                remap
            }
            _ => Vec::new(),
        };
        out.push(Channel { attribute, remap });
    }
    Ok(out)
}

fn morph_remap<'a>(
    names: &'a [Value],
    ids: &[Value],
    morph_names: &mut Vec<&'a str>,
    budget: &mut usize,
    memory: &mut MemBudget,
) -> Result<Vec<Option<i64>>> {
    let count = names.len().min(ids.len());
    let remap_len = morph_names.len().saturating_add(count);
    Budget::spend(budget, remap_len, "morph remaps")?;
    memory.slots::<Option<i64>>(remap_len)?;
    memory.slots::<&str>(count)?;
    let mut remap = Vec::with_capacity(remap_len);
    remap.resize(morph_names.len(), None);
    for (name, id) in names.iter().zip(ids) {
        morph_names.push(name.as_str().unwrap_or_default());
        remap.push(id.as_i64());
    }
    Ok(remap)
}

/// The model's clips as Source2Viewer lists them: per sequence (`ASEQ`), its name and the
/// animation its first fetch reference names; then every animation no sequence took the name
/// of. Without sequences, the animations themselves.
type ListedClip<'a> = (&'a str, &'a Value, Option<&'a Value>);

pub(super) fn listing<'a>(
    sequences: Option<&'a Value>,
    descs: &'a [Value],
    memory: &mut MemBudget,
) -> Result<Vec<ListedClip<'a>>> {
    let seq_count = sequences.map_or(0, |seq| seq.array("m_localS1SeqDescArray").len());
    let count = seq_count.saturating_add(descs.len());
    if count > super::sequence::MAX_SEQUENCES {
        return Err(malformed(
            "animation",
            "too many clip and sequence descriptors",
        ));
    }
    memory.slots::<ListedClip<'_>>(count)?;
    let mut out = Vec::with_capacity(count);
    let mut taken = HashSet::new();
    if let Some(sequences) = sequences {
        memory.slots::<(String, &Value)>(descs.len().saturating_mul(2))?;
        memory.slots::<&str>(seq_count.saturating_mul(2))?;
        // Names are matched as Source matches them, without regard to case; the first of names
        // that differ only in case wins.
        let mut by_name: HashMap<String, &Value> = HashMap::with_capacity(descs.len());
        for desc in descs {
            let name = desc.str_field("m_name").unwrap_or_default();
            by_name.entry(name.to_ascii_lowercase()).or_insert(desc);
        }
        let referenced = sequences.array("m_localSequenceNameArray");
        for sequence in sequences.array("m_localS1SeqDescArray") {
            let first = sequence
                .get("m_fetch")
                .and_then(|f| f.array("m_localReferenceArray").first())
                .and_then(Value::as_usize)
                .and_then(|i| referenced.get(i))
                .and_then(Value::as_str);
            if let Some(&desc) = first.and_then(|f| by_name.get(&f.to_ascii_lowercase())) {
                let own = sequence.str_field("m_sName").unwrap_or_default();
                taken.insert(own);
                out.push((own, desc, Some(sequence)));
            }
        }
    }
    for desc in descs {
        let name = desc.str_field("m_name").unwrap_or_default();
        if !taken.contains(name) {
            out.push((name, desc, None));
        }
    }
    Ok(out)
}

/// What decoding may still spend.
#[derive(Clone, Copy)]
struct Budget {
    bone_frames: usize,
    work: usize,
}

impl Budget {
    fn new() -> Self {
        Self {
            bone_frames: MAX_BONE_FRAMES,
            work: MAX_WORK,
        }
    }

    fn spend(left: &mut usize, cost: usize, what: &str) -> Result<()> {
        *left = left
            .checked_sub(cost)
            .ok_or_else(|| malformed("animation", format!("more {what} than a model has")))?;
        Ok(())
    }
}

/// The animation block's segments, parsed when a clip first uses them.
struct Segments<'a> {
    list: &'a [Value],
    codecs: Vec<&'a str>,
    channels: Vec<Channel>,
    built: HashMap<usize, Option<Segment<'a>>>,
}

impl<'a> Segments<'a> {
    fn get(
        &mut self,
        i: usize,
        budget: &mut Budget,
        memory: &mut MemBudget,
    ) -> Result<Option<&Segment<'a>>> {
        if !self.built.contains_key(&i) {
            let desc = self
                .list
                .get(i)
                .ok_or_else(|| malformed("animation", format!("no segment {i}")))?;
            let container = desc
                .get("m_container")
                .and_then(Value::as_blob)
                .ok_or_else(|| malformed("animation", format!("segment {i} has no data")))?;
            let channel = desc
                .get("m_nLocalChannel")
                .and_then(Value::as_u64)
                .and_then(|c| self.channels.get(usize::try_from(c).ok()?))
                .ok_or_else(|| malformed("animation", format!("segment {i} has no channel")))?;
            // Parsing looks at every element and every bone.
            let cost = container.len() / 2 + channel.remap.len();
            Budget::spend(&mut budget.work, cost, "segment bones")?;
            let segment = Segment::parse_in(
                container,
                &self.codecs,
                channel.attribute,
                &channel.remap,
                memory,
            )?;
            memory.slots::<(usize, Option<Segment<'a>>)>(2)?;
            self.built.insert(i, segment);
        }
        Ok(self.built.get(&i).and_then(Option::as_ref))
    }
}

/// A run of frames and the segments that hold them (`m_frameblockArray`), ends included.
struct FrameBlock {
    start: usize,
    end: usize,
    segments: Vec<usize>,
}

/// Root motion up to a frame, in Source coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct RootMovement {
    /// Last frame of the movement segment.
    pub end_frame: i64,
    /// Cumulative yaw in degrees.
    pub angle: f32,
    /// Cumulative position in inches.
    pub position: [f32; 3],
    /// Authored motion flags.
    pub flags: i64,
    /// Direction vector.
    pub direction: Option<[f32; 3]>,
    /// Authored starting velocity.
    pub initial_velocity: Option<f32>,
    /// Authored ending velocity.
    pub final_velocity: Option<f32>,
}

#[derive(Clone, Copy)]
enum Output {
    Gltf { trajectory: bool, delta: bool },
    Source,
}

pub(super) struct Decoder<'a> {
    bones: &'a [SourceBone],
    segments: Segments<'a>,
    morph_names: Vec<&'a str>,
    budget: Budget,
}

impl<'a> Decoder<'a> {
    #[cfg(test)]
    pub(super) fn new(
        animation: &'a Value,
        group: &'a Value,
        bones: &'a [SourceBone],
        morphs: bool,
    ) -> Result<Self> {
        Self::new_in(
            animation,
            group,
            bones,
            morphs,
            &mut MemBudget::named("animation decode"),
        )
    }

    pub(super) fn new_in(
        animation: &'a Value,
        group: &'a Value,
        bones: &'a [SourceBone],
        morphs: bool,
        memory: &mut MemBudget,
    ) -> Result<Self> {
        let mut morph_names = Vec::new();
        let channels = channels(
            group.get("m_decodeKey"),
            bones,
            morphs.then_some(&mut morph_names),
            memory,
        )?;
        let codecs = animation.array("m_decoderArray");
        memory.slots::<&str>(codecs.len())?;
        Ok(Self {
            bones,
            segments: Segments {
                list: animation.array("m_segmentArray"),
                codecs: codecs
                    .iter()
                    .map(|decoder| decoder.str_field("m_szName").unwrap_or_default())
                    .collect(),
                channels,
                built: HashMap::new(),
            },
            morph_names,
            budget: Budget::new(),
        })
    }

    pub(super) fn source_tracks(
        &mut self,
        desc: &Value,
        memory: &mut MemBudget,
    ) -> Result<SourceTracks> {
        self.decode(desc, Output::Source, memory)
    }

    fn decode(
        &mut self,
        desc: &Value,
        output: Output,
        memory: &mut MemBudget,
    ) -> Result<SourceTracks> {
        let (data, frame_count_field) = super::sequence::frame_data(desc);
        let frames = frame_count(frame_count_field)?;
        self.spend_frames(frames)?;
        let fps = frame_rate(desc)?;
        let blocks = frame_blocks(data, &mut self.budget, memory)?;
        let movements = if matches!(
            output,
            Output::Gltf {
                trajectory: false,
                ..
            }
        ) {
            Vec::new()
        } else {
            movements(
                desc,
                &mut self.budget,
                matches!(output, Output::Source),
                memory,
            )?
        };
        self.charge_buffers(memory)?;
        let mut pose: Vec<_> = self.bones.iter().map(rest_pose).collect();
        let mut morphs = vec![None; self.morph_names.len()];
        let mut writers: Vec<TrackWriter> =
            self.bones.iter().map(|_| TrackWriter::default()).collect();
        let mut morph_writers: Vec<_> = self
            .morph_names
            .iter()
            .map(|_| KeyWriter::default())
            .collect();
        for frame in 0..frames {
            self.read_frame(&blocks, frame, &mut pose, &mut morphs, memory)?;
            let time = frame as f32 / fps;
            let previous = (frame as f32 - 1.0) / fps;
            let motion = if matches!(
                output,
                Output::Gltf {
                    trajectory: true,
                    ..
                }
            ) && !movements.is_empty()
            {
                Budget::spend(&mut self.budget.work, movements.len(), "movements")?;
                Some(root_motion(&movements, frame))
            } else {
                None
            };
            for ((bone, now), writer) in self.bones.iter().zip(&pose).zip(&mut writers) {
                let composed;
                let now = if matches!(output, Output::Gltf { delta: true, .. }) {
                    composed = over_bind(bone, now);
                    &composed
                } else {
                    now
                };
                writer.submit_in(
                    [time, previous],
                    now,
                    bone.parent.is_none(),
                    motion,
                    output,
                    memory,
                )?;
            }
            for (writer, value) in morph_writers.iter_mut().zip(&morphs) {
                if let Some(value) = value {
                    writer.submit([time, previous], [finite(*value)], memory)?;
                }
            }
        }
        if frames == 0 && matches!(output, Output::Gltf { .. }) {
            for ((bone, now), writer) in self.bones.iter().zip(&pose).zip(&mut writers) {
                writer.submit_in([0.0; 2], now, bone.parent.is_none(), None, output, memory)?;
            }
        }
        let end = frames.saturating_sub(1) as f32 / fps;
        finish_tracks(
            writers,
            &self.morph_names,
            morph_writers,
            movements,
            end,
            memory,
        )
    }

    fn spend_frames(&mut self, frames: usize) -> Result<()> {
        let channels = self
            .bones
            .len()
            .saturating_add(self.morph_names.len())
            .max(1);
        Budget::spend(
            &mut self.budget.bone_frames,
            frames.max(1).saturating_mul(channels),
            "frames",
        )
    }

    fn charge_buffers(&self, memory: &mut MemBudget) -> Result<()> {
        memory.slots::<BonePose>(self.bones.len())?;
        memory.slots::<TrackWriter>(self.bones.len())?;
        memory.slots::<Track>(self.bones.len())?;
        memory.slots::<Option<f32>>(self.morph_names.len())?;
        memory.slots::<KeyWriter<1>>(self.morph_names.len())?;
        memory.slots::<MorphTrack>(self.morph_names.len())?;
        for name in &self.morph_names {
            memory.string_of(name.len())?;
        }
        Ok(())
    }

    fn read_frame(
        &mut self,
        blocks: &[FrameBlock],
        frame: usize,
        pose: &mut [BonePose],
        morphs: &mut [Option<f32>],
        memory: &mut MemBudget,
    ) -> Result<()> {
        Budget::spend(&mut self.budget.work, blocks.len().max(1), "frame blocks")?;
        for block in blocks
            .iter()
            .filter(|block| (block.start..=block.end).contains(&frame))
        {
            Budget::spend(
                &mut self.budget.work,
                block.segments.len(),
                "segment visits",
            )?;
            for &index in &block.segments {
                if let Some(segment) = self.segments.get(index, &mut self.budget, memory)? {
                    Budget::spend(&mut self.budget.work, segment.work(), "segment reads")?;
                    segment.read(frame - block.start, pose, morphs)?;
                }
            }
        }
        Ok(())
    }
}

fn rest_pose(bone: &SourceBone) -> BonePose {
    BonePose {
        position: bone.position,
        rotation: bone.rotation,
        scale: bone.scale,
        authored: 0,
    }
}

/// Legacy sequence angles post-multiply bind rotations. Position is additive in the
/// parent's axes and scale is stored relative to one. Unkeyed channels keep bind values.
fn over_bind(bone: &SourceBone, delta: &BonePose) -> BonePose {
    let mut pose = rest_pose(bone);
    if delta.authored & Attribute::Position.bit() != 0 {
        pose.position = std::array::from_fn(|i| bone.position[i] + delta.position[i]);
    }
    if delta.authored & Attribute::Angle.bit() != 0 {
        pose.rotation = multiply(bone.rotation, delta.rotation);
    }
    if delta.authored & Attribute::Scale.bit() != 0 {
        pose.scale = bone.scale + (delta.scale - 1.0);
    }
    pose
}

fn finish_tracks(
    writers: Vec<TrackWriter>,
    morph_names: &[&str],
    morph_writers: Vec<KeyWriter<1>>,
    movements: Vec<RootMovement>,
    end: f32,
    memory: &mut MemBudget,
) -> Result<SourceTracks> {
    let bones = writers
        .into_iter()
        .map(|writer| writer.finish_in(end, memory))
        .collect::<Result<_>>()?;
    let morphs = morph_names
        .iter()
        .zip(morph_writers)
        .filter_map(|(name, writer)| {
            writer.last.map(|_| {
                Ok(MorphTrack {
                    name: (*name).to_owned(),
                    keys: writer.finish(end, memory)?,
                })
            })
        })
        .collect::<Result<_>>()?;
    Ok(SourceTracks {
        bones,
        morphs,
        movements,
    })
}

fn frame_count(field: Option<&Value>) -> Result<usize> {
    let frames = field
        .and_then(Value::as_usize)
        .ok_or_else(|| malformed("animation", "no frame count"))?;
    if frames > MAX_FRAMES {
        return Err(malformed(
            "animation",
            format!("{frames} frames, more than {MAX_FRAMES}"),
        ));
    }
    Ok(frames)
}

/// A bone's local transform in glTF's frame: the decoded pose, moved by the root motion on a
/// root bone. Non-finite values (only a damaged file has them) become zero.
fn local(pose: &BonePose, motion: Option<([f32; 3], f32)>, root: bool) -> Keyframe {
    let (mut position, mut rotation) = (pose.position, pose.rotation);
    if let Some((offset, degrees)) = motion {
        let half = degrees.to_radians() * 0.5;
        let yaw = [0.0, 0.0, half.sin(), half.cos()];
        let moved = rotate(yaw, position);
        position = [0, 1, 2].map(|i| moved[i] + offset[i]);
        rotation = multiply(yaw, rotation);
    }
    let (translation, rotation) = bone_to_gltf(position, rotation, root);
    (translation, rotation, [finite(pose.scale); 3])
}

type Keyframe = ([f32; 3], [f32; 4], [f32; 3]);

/// Frames a second; zero or less plays at one, as Source2Viewer does.
fn frame_rate(desc: &Value) -> Result<f32> {
    let fps = desc.get("fps").and_then(Value::as_f64).unwrap_or(0.0) as f32;
    if fps <= 0.0 {
        return Ok(1.0);
    }
    if !(MIN_FPS..=MAX_FPS).contains(&fps) {
        return Err(malformed("animation", format!("{fps} frames a second")));
    }
    Ok(fps)
}

fn frame_blocks(
    data: &Value,
    budget: &mut Budget,
    memory: &mut MemBudget,
) -> Result<Vec<FrameBlock>> {
    let list = data.array("m_frameblockArray");
    Budget::spend(&mut budget.work, list.len(), "frame blocks")?;
    memory.slots::<FrameBlock>(list.len())?;
    let mut blocks = Vec::with_capacity(list.len());
    for block in list {
        let start = block.get("m_nStartFrame");
        let end = block.get("m_nEndFrame");
        let raw_segments = block.array("m_segmentIndexArray");
        Budget::spend(&mut budget.work, raw_segments.len(), "frame block segments")?;
        // A placeholder can omit its range or store the empty inclusive range [0, -1].
        if raw_segments.is_empty()
            && ((start.is_none() && end.is_none())
                || (start.and_then(Value::as_usize) == Some(0)
                    && end.and_then(Value::as_i64) == Some(-1)))
        {
            continue;
        }
        memory.slots::<usize>(raw_segments.len())?;
        let segments = raw_segments
            .iter()
            .map(Value::as_usize)
            .collect::<Option<Vec<_>>>();
        let (Some(start), Some(end), Some(segments)) = (
            start.and_then(Value::as_usize),
            end.and_then(Value::as_usize),
            segments,
        ) else {
            return Err(malformed("animation", "a frame block without its range"));
        };
        blocks.push(FrameBlock {
            start,
            end,
            segments,
        });
    }
    Ok(blocks)
}

fn movements(
    desc: &Value,
    budget: &mut Budget,
    source: bool,
    memory: &mut MemBudget,
) -> Result<Vec<RootMovement>> {
    let list = desc.array("m_movementArray");
    Budget::spend(&mut budget.work, list.len(), "movements")?;
    memory.slots::<RootMovement>(list.len())?;
    list.iter()
        .map(|m| {
            let end = m.get("endframe").and_then(Value::as_i64);
            let angle = m.get("angle").and_then(Value::as_f64);
            match (end, angle, floats::<3>(m.get("position"))) {
                (Some(end_frame), Some(angle), Ok(position)) => Ok(RootMovement {
                    end_frame,
                    angle: angle as f32,
                    position,
                    flags: m
                        .get("motionflags")
                        .and_then(Value::as_i64)
                        .unwrap_or_default(),
                    direction: m
                        .get("vector")
                        .filter(|_| source)
                        .map(|v| floats(Some(v)))
                        .transpose()?,
                    initial_velocity: m.f32_field("v0"),
                    final_velocity: m.f32_field("v1"),
                }),
                _ => Err(malformed(
                    "animation",
                    "a movement without its end or offset",
                )),
            }
        })
        .collect()
}

/// The root's offset (planar) and yaw in degrees at `frame`: interpolated from the previous
/// movement's towards the one the frame is in, by the frame over that movement's end frame,
/// as Source2Viewer 20 does.
fn root_motion(movements: &[RootMovement], frame: usize) -> ([f32; 3], f32) {
    let frame = frame as i64;
    let index = movements
        .iter()
        .position(|m| m.end_frame > frame)
        .unwrap_or(movements.len() - 1);
    let next = &movements[index];
    let (from, from_angle) = match index.checked_sub(1) {
        Some(i) => (movements[i].position, movements[i].angle),
        None => ([0.0; 3], 0.0),
    };
    let t = if next.end_frame > 0 {
        frame as f32 / next.end_frame as f32
    } else {
        1.0
    };
    let lerp = |a: f32, b: f32| a * (1.0 - t) + b * t;
    let position = [
        lerp(from[0], next.position[0]),
        lerp(from[1], next.position[1]),
        0.0,
    ];
    (position, lerp(from_angle, next.angle))
}

#[derive(Default)]
struct TrackWriter {
    rotation: KeyWriter<4>,
    translation: KeyWriter<3>,
    scale: KeyWriter<3>,
}

impl TrackWriter {
    #[cfg(test)]
    fn submit(
        &mut self,
        time: f32,
        previous: f32,
        pose: &BonePose,
        root: bool,
        motion: Option<([f32; 3], f32)>,
        output: Output,
    ) -> Result<()> {
        self.submit_in(
            [time, previous],
            pose,
            root,
            motion,
            output,
            &mut MemBudget::named("animation"),
        )
    }

    fn submit_in(
        &mut self,
        times: [f32; 2],
        pose: &BonePose,
        root: bool,
        motion: Option<([f32; 3], f32)>,
        output: Output,
        memory: &mut MemBudget,
    ) -> Result<()> {
        match output {
            Output::Gltf { .. } => {
                let (translation, rotation, scale) = local(pose, motion.filter(|_| root), root);
                self.rotation.submit(times, rotation, memory)?;
                self.translation.submit(times, translation, memory)?;
                self.scale.submit(times, scale, memory)?;
            }
            Output::Source => {
                if pose.authored & Attribute::Angle.bit() != 0 {
                    self.rotation
                        .submit(times, pose.rotation.map(finite), memory)?;
                }
                if pose.authored & Attribute::Position.bit() != 0 {
                    self.translation
                        .submit(times, pose.position.map(finite), memory)?;
                }
                if pose.authored & Attribute::Scale.bit() != 0 {
                    self.scale.submit(times, [finite(pose.scale); 3], memory)?;
                }
            }
        }
        Ok(())
    }

    #[cfg(test)]
    fn finish(self, end: f32) -> Track {
        self.finish_in(end, &mut MemBudget::named("animation"))
            .unwrap()
    }

    fn finish_in(self, end: f32, memory: &mut MemBudget) -> Result<Track> {
        Ok(Track {
            rotation: self.rotation.finish(end, memory)?,
            translation: self.translation.finish(end, memory)?,
            scale: self.scale.finish(end, memory)?,
        })
    }
}

impl<const N: usize> Keys<N> {
    fn push(&mut self, time: f32, value: [f32; N], memory: &mut MemBudget) -> Result<()> {
        let len = self.times.len();
        if len == self.times.capacity() || len == self.values.capacity() {
            let additional = len.max(4);
            memory.slots::<(f32, [f32; N])>(additional)?;
            self.times.reserve_exact(additional);
            self.values.reserve_exact(additional);
        }
        self.times.push(time);
        self.values.push(value);
        Ok(())
    }
}

/// Writes a channel's keyframes, leaving out the inside of every run of equal values.
#[derive(Default)]
struct KeyWriter<const N: usize> {
    keys: Keys<N>,
    last: Option<[f32; N]>,
    skipped: bool,
}

impl<const N: usize> KeyWriter<N> {
    fn submit(
        &mut self,
        [time, previous]: [f32; 2],
        value: [f32; N],
        memory: &mut MemBudget,
    ) -> Result<()> {
        if self.last == Some(value) {
            self.skipped = true;
            return Ok(());
        }
        if let Some(last) = self.last.filter(|_| self.skipped) {
            // The run's end, so the interpolation starts from it and not from the run's start.
            self.skipped = false;
            self.keys.push(previous, last, memory)?;
        }
        if self.keys.times.last().is_some_and(|&t| t >= time) {
            return Err(malformed("animation", "keyframe times do not increase"));
        }
        self.keys.push(time, value, memory)?;
        self.last = Some(value);
        Ok(())
    }

    /// The keys, with the end of a run that lasted to the last frame, at `end`.
    fn finish(mut self, end: f32, memory: &mut MemBudget) -> Result<Keys<N>> {
        if let Some(last) = self.last.filter(|_| self.skipped) {
            self.keys.push(end, last, memory)?;
        }
        Ok(self.keys)
    }
}
