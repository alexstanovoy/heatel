//! Source 2 AnimGraph2 (`CNm*`) resources: skeletons (`vnmskel_c`), quantized animation clips
//! (`vnmclip_c`), graph definitions (`vnmgraph_c`), and graph variations (`vnmvar_c`).

use std::collections::HashMap;

use super::clip::{Clip, ClipTracks, Keys, Track};
use crate::budget::Budget;
use crate::coords::{bone_to_gltf, finite, unit_rotation};
use crate::error::{Result, malformed};
use crate::kv3::Value;
use crate::model::SourceBone;
use crate::resource::Resource;

const WHAT: &str = "animgraph2";
const MAX_BONES: usize = 4096;
const MAX_FRAMES: usize = 1 << 20;
const MAX_BONE_FRAMES: usize = 1 << 21;
const MAX_NODES: usize = 1 << 16;
const MAX_RESOURCES: usize = 1 << 14;
const MAX_POSE_U16S: usize = 1 << 25;
const INV_SQRT_2: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// One bone's rest transform from a `vnmskel_c` (`CNmSkeleton`), in Source coordinates (inches,
/// XYZW quaternion).
#[derive(Clone, Debug, PartialEq)]
pub struct NmBone {
    /// Bone name (`m_boneIDs`).
    pub name: String,
    /// Parent bone index in [`NmSkeleton::bones`], or `None` for a root bone.
    pub parent: Option<usize>,
    /// Parent-space reference translation in inches.
    pub parent_translation: [f32; 3],
    /// Parent-space reference uniform scale.
    pub parent_scale: f32,
    /// Parent-space reference rotation quaternion `[x, y, z, w]`.
    pub parent_rotation: [f32; 4],
    /// Model-space reference translation in inches.
    pub model_translation: [f32; 3],
    /// Model-space reference uniform scale.
    pub model_scale: f32,
    /// Model-space reference rotation quaternion `[x, y, z, w]`.
    pub model_rotation: [f32; 4],
}

/// A compiled AnimGraph2 skeleton (`vnmskel_c`, `CNmSkeleton`).
#[derive(Clone, Debug, PartialEq)]
pub struct NmSkeleton {
    /// Skeleton identifier (`m_ID`).
    pub id: String,
    /// Bones in skeleton order (parents before children).
    pub bones: Vec<NmBone>,
    /// Number of bones sampled at low LOD (`m_numBonesToSampleAtLowLOD`).
    pub low_lod_bones: usize,
    /// Whether this skeleton represents a prop (`m_bIsPropSkeleton`).
    pub is_prop: bool,
    /// Referenced secondary skeleton paths (`m_secondarySkeletons`).
    pub secondary_skeletons: Vec<String>,
}

/// Quantization range (`m_flRangeStart`, `m_flRangeLength`) for one scalar channel in a `vnmclip_c`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NmQuantRange {
    /// Value at quantized `0` (also the static value when the track is static).
    pub start: f32,
    /// Span added at quantized `65535`.
    pub length: f32,
}

impl NmQuantRange {
    fn read(value: Option<&Value>, fallback_start: f32) -> Result<Self> {
        let Some(value) = value else {
            return Ok(Self {
                start: fallback_start,
                length: 0.0,
            });
        };
        let start = opt_f32(value.get("m_flRangeStart"), fallback_start)?;
        let length = opt_f32(value.get("m_flRangeLength"), 0.0)?;
        Ok(Self { start, length })
    }

    fn decode(self, raw: u16) -> f32 {
        finite(self.start + (f32::from(raw) / 65535.0) * self.length)
    }
}

/// Per-bone track compression metadata (`m_trackCompressionSettings`) in a `vnmclip_c`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NmTrackCompression {
    /// Quantization range for translation X.
    pub translation_x: NmQuantRange,
    /// Quantization range for translation Y.
    pub translation_y: NmQuantRange,
    /// Quantization range for translation Z.
    pub translation_z: NmQuantRange,
    /// Quantization range for uniform scale.
    pub scale: NmQuantRange,
    /// Offset in `u16` words from each frame's base offset in [`NmClip::pose_data`].
    pub track_read_offset: usize,
    /// Static rotation quaternion `[x, y, z, w]` used when [`Self::rotation_static`] is true.
    pub constant_rotation: [f32; 4],
    /// Whether rotation is constant across all frames.
    pub rotation_static: bool,
    /// Whether translation is constant across all frames.
    pub translation_static: bool,
    /// Whether scale is constant across all frames.
    pub scale_static: bool,
}

impl NmTrackCompression {
    /// Number of `u16` words this track reads per frame when dynamic.
    pub fn dynamic_words(&self) -> usize {
        usize::from(!self.rotation_static) * 3
            + usize::from(!self.translation_static) * 3
            + usize::from(!self.scale_static)
    }
}

/// A compiled AnimGraph2 animation clip (`vnmclip_c`, `CNmClip`).
#[derive(Clone, Debug, PartialEq)]
pub struct NmClip {
    /// Target AnimGraph2 skeleton path (`m_skeleton`).
    pub skeleton: String,
    /// Authored frame count (`m_nNumFrames`).
    pub num_frames: usize,
    /// Clip duration in seconds (`m_flDuration`).
    pub duration: f32,
    /// Whether the clip is additive (`m_bIsAdditive`).
    pub is_additive: bool,
    /// Per-bone compression descriptors (`m_trackCompressionSettings`).
    pub tracks: Vec<NmTrackCompression>,
    /// Per-frame starting offsets in `u16` words into [`Self::pose_data`].
    pub pose_offsets: Vec<usize>,
    /// Quantized per-frame pose words decoded from `m_compressedPoseData`.
    pub pose_data: Vec<u16>,
    /// Referenced secondary clip paths (`m_secondaryAnimations`).
    pub secondary_animations: Vec<String>,
}

/// A compiled AnimGraph2 graph definition (`vnmgraph_c`, `CNmGraphDefinition`).
#[derive(Clone, Debug, PartialEq)]
pub struct NmGraph {
    /// Variation identifier (`m_variationID`).
    pub variation_id: String,
    /// Skeleton path (`m_skeleton`).
    pub skeleton: String,
    /// Root node index (`m_nRootNodeIdx`).
    pub root_node_idx: i32,
    /// Control parameter names (`m_controlParameterIDs`).
    pub control_parameters: Vec<String>,
    /// Virtual parameter names (`m_virtualParameterIDs`).
    pub virtual_parameters: Vec<String>,
    /// Authored node paths (`m_nodePaths`).
    pub node_paths: Vec<String>,
    /// Class names (`_class`) of nodes in `m_nodes`.
    pub node_classes: Vec<String>,
    /// Referenced resource paths (`m_resources`, typically `.vnmclip` / `.vnmgraph`).
    pub resources: Vec<String>,
    /// Supported secondary skeletons (`m_supportedSecondarySkeletons`).
    pub secondary_skeletons: Vec<String>,
}

/// A compiled AnimGraph2 graph variation (`vnmvar_c`, `CNmGraphVariation`).
#[derive(Clone, Debug, PartialEq)]
pub struct NmVariation {
    /// Base graph definition path (`m_graphDefinition`).
    pub graph_definition: String,
    /// Variation identifier (`m_dataSet.m_variationID`).
    pub variation_id: String,
    /// Skeleton path (`m_dataSet.m_skeleton`).
    pub skeleton: String,
    /// Referenced clip/animation resource paths in `m_dataSet.m_data`.
    pub clip_resources: Vec<String>,
}

impl NmSkeleton {
    /// Reads a compiled `vnmskel_c` resource within `budget`.
    pub fn read(resource: &Resource, budget: &mut Budget) -> Result<Self> {
        read_data(resource, "vnmskel", budget, Self::from_data)
    }

    /// Reads an `NmSkeleton` from a decoded `DATA` tree within `budget`.
    pub fn from_data(data: &Value, budget: &mut Budget) -> Result<Self> {
        let names = data.array("m_boneIDs");
        let parents = data.array("m_parentIndices");
        let parent_poses = data.array("m_parentSpaceReferencePose");
        let model_poses = data.array("m_modelSpaceReferencePose");
        if names.len() > MAX_BONES {
            return Err(malformed(WHAT, format!("too many bones ({})", names.len())));
        }
        if parents.len() != names.len() {
            return Err(malformed(
                WHAT,
                format!(
                    "m_parentIndices length {} does not match m_boneIDs length {}",
                    parents.len(),
                    names.len()
                ),
            ));
        }
        for (poses, field) in [
            (parent_poses, "m_parentSpaceReferencePose"),
            (model_poses, "m_modelSpaceReferencePose"),
        ] {
            if !poses.is_empty() && poses.len() != names.len() {
                return Err(malformed(
                    WHAT,
                    format!("{field} length does not match m_boneIDs"),
                ));
            }
        }
        budget.slots::<NmBone>(names.len())?;
        let mut bones = Vec::with_capacity(names.len());
        for (i, name_val) in names.iter().enumerate() {
            let name = budget.copy(name_val.as_str().unwrap_or_default())?;
            let raw_parent = parents[i]
                .as_i64()
                .ok_or_else(|| malformed(WHAT, format!("bone {i} parent index is not an int")))?;
            let parent = if raw_parent < 0 {
                None
            } else {
                let p = usize::try_from(raw_parent).ok().filter(|&p| p < i);
                if p.is_none() && usize::try_from(raw_parent).is_ok_and(|p| p >= names.len()) {
                    return Err(malformed(
                        WHAT,
                        format!("bone {i} parent index {raw_parent} out of bounds"),
                    ));
                }
                p
            };
            let (parent_translation, parent_scale, parent_rotation) =
                opt_transform8(parent_poses, i)?;
            let (model_translation, model_scale, model_rotation) = opt_transform8(model_poses, i)?;
            bones.push(NmBone {
                name,
                parent,
                parent_translation,
                parent_scale,
                parent_rotation,
                model_translation,
                model_scale,
                model_rotation,
            });
        }
        Ok(Self {
            id: str_copy(data, "m_ID", budget)?,
            bones,
            low_lod_bones: data.usize_field("m_numBonesToSampleAtLowLOD").unwrap_or(0),
            is_prop: bool_field(data, "m_bIsPropSkeleton", false),
            secondary_skeletons: string_list(
                data.array("m_secondarySkeletons"),
                MAX_RESOURCES,
                budget,
            )?,
        })
    }
}

impl NmClip {
    /// Reads a compiled `vnmclip_c` resource within `budget`.
    pub fn read(resource: &Resource, budget: &mut Budget) -> Result<Self> {
        read_data(resource, "vnmclip", budget, Self::from_data)
    }

    /// Reads an `NmClip` from a decoded `DATA` tree within `budget`.
    pub fn from_data(data: &Value, budget: &mut Budget) -> Result<Self> {
        let skeleton = str_copy(data, "m_skeleton", budget)?;
        let num_frames = data
            .usize_field("m_nNumFrames")
            .ok_or_else(|| malformed(WHAT, "vnmclip missing m_nNumFrames"))?;
        if num_frames > MAX_FRAMES {
            return Err(malformed(
                WHAT,
                format!("vnmclip frame count {num_frames} exceeds limit"),
            ));
        }
        let duration = opt_f32(data.get("m_flDuration"), 0.0)?;
        if duration < 0.0 {
            return Err(malformed(WHAT, "vnmclip negative duration"));
        }
        let is_additive = bool_field(data, "m_bIsAdditive", false);

        let raw_tracks = data.array("m_trackCompressionSettings");
        if raw_tracks.len() > MAX_BONES {
            return Err(malformed(
                WHAT,
                format!("vnmclip track count {} exceeds limit", raw_tracks.len()),
            ));
        }
        budget.slots::<NmTrackCompression>(raw_tracks.len())?;
        let mut tracks = Vec::with_capacity(raw_tracks.len());
        let mut next_track_offset = 0;
        let mut frame_words = 0;
        for raw in raw_tracks {
            let translation_x = NmQuantRange::read(raw.get("m_translationRangeX"), 0.0)?;
            let translation_y = NmQuantRange::read(raw.get("m_translationRangeY"), 0.0)?;
            let translation_z = NmQuantRange::read(raw.get("m_translationRangeZ"), 0.0)?;
            let scale = NmQuantRange::read(raw.get("m_scaleRange"), 1.0)?;
            let track_read_offset = match raw.get("m_nTrackReadOffset") {
                None => next_track_offset,
                Some(_) => raw
                    .usize_field("m_nTrackReadOffset")
                    .ok_or_else(|| malformed(WHAT, "invalid track read offset"))?,
            };
            let constant_rotation = match raw.get("m_constantRotation") {
                Some(v) => unit_rotation(read_f32_array::<4>(v)?).unwrap_or([0.0, 0.0, 0.0, 1.0]),
                None => [0.0, 0.0, 0.0, 1.0],
            };
            let track = NmTrackCompression {
                translation_x,
                translation_y,
                translation_z,
                scale,
                track_read_offset,
                constant_rotation,
                rotation_static: bool_field(raw, "m_bIsRotationStatic", true),
                translation_static: bool_field(raw, "m_bIsTranslationStatic", true),
                scale_static: bool_field(raw, "m_bIsScaleStatic", true),
            };
            let words = track.dynamic_words();
            if words > 0 {
                next_track_offset = track_read_offset
                    .checked_add(words)
                    .ok_or_else(|| malformed(WHAT, "vnmclip pose track reads past pose data"))?;
                frame_words = frame_words.max(next_track_offset);
            }
            tracks.push(track);
        }

        let raw_offsets = data.array("m_compressedPoseOffsets");
        if raw_offsets.len() > MAX_FRAMES {
            return Err(malformed(WHAT, "vnmclip too many pose offsets"));
        }
        budget.slots::<usize>(raw_offsets.len())?;
        let mut pose_offsets = Vec::with_capacity(raw_offsets.len());
        for value in raw_offsets {
            pose_offsets.push(
                value
                    .as_usize()
                    .ok_or_else(|| malformed(WHAT, "invalid compressed pose offset"))?,
            );
        }

        let pose_data = decode_pose_words(data.get("m_compressedPoseData"), budget)?;
        let secondary_animations =
            string_list(data.array("m_secondaryAnimations"), MAX_RESOURCES, budget)?;

        if frame_words > 0 && num_frames > 0 {
            let offsets = pose_offsets.get(..num_frames).ok_or_else(|| {
                malformed(
                    WHAT,
                    format!(
                        "vnmclip has {} pose offsets for {num_frames} frames",
                        pose_offsets.len()
                    ),
                )
            })?;
            // The furthest track end covers every access in a frame.
            if pose_data
                .len()
                .checked_sub(frame_words)
                .is_none_or(|last| offsets.iter().any(|&offset| offset > last))
            {
                return Err(malformed(WHAT, "vnmclip pose track reads past pose data"));
            }
        }

        Ok(Self {
            skeleton,
            num_frames,
            duration,
            is_additive,
            tracks,
            pose_offsets,
            pose_data,
            secondary_animations,
        })
    }

    /// Decodes the quantized bone pose for `track_index` at `frame` in Source space
    /// `(translation_inches, rotation_xyzw, uniform_scale)`.
    pub fn sample_track(
        &self,
        track_index: usize,
        frame: usize,
    ) -> Result<([f32; 3], [f32; 4], f32)> {
        if frame >= self.num_frames {
            return Err(malformed(WHAT, format!("no frame {frame}")));
        }
        let track = self
            .tracks
            .get(track_index)
            .ok_or_else(|| malformed(WHAT, format!("no track {track_index}")))?;
        let words = track.dynamic_words();
        let mut pose = if words > 0 {
            let frame_off = *self
                .pose_offsets
                .get(frame)
                .ok_or_else(|| malformed(WHAT, format!("no pose offset for frame {frame}")))?;
            let start = frame_off
                .checked_add(track.track_read_offset)
                .ok_or_else(|| malformed(WHAT, "pose offset overflow"))?;
            start
                .checked_add(words)
                .and_then(|end| self.pose_data.get(start..end))
                .ok_or_else(|| malformed(WHAT, "vnmclip pose track reads past pose data"))?
        } else {
            &[]
        };
        let rotation = if track.rotation_static {
            track.constant_rotation
        } else {
            let (slice, remaining) = pose.split_at(3);
            pose = remaining;
            decode_quaternion48(slice[0], slice[1], slice[2])
        };
        let translation = if track.translation_static {
            [
                finite(track.translation_x.start),
                finite(track.translation_y.start),
                finite(track.translation_z.start),
            ]
        } else {
            let (slice, remaining) = pose.split_at(3);
            pose = remaining;
            [
                track.translation_x.decode(slice[0]),
                track.translation_y.decode(slice[1]),
                track.translation_z.decode(slice[2]),
            ]
        };
        let scale = if track.scale_static {
            finite(track.scale.start)
        } else {
            track.scale.decode(pose[0])
        };
        Ok((translation, rotation, scale))
    }

    /// Decodes this clip into glTF-space [`Clip`] tracks aligned to `nm_skeleton`'s bone order.
    pub fn to_clip(
        &self,
        name: &str,
        nm_skeleton: &NmSkeleton,
        budget: &mut Budget,
    ) -> Result<Clip> {
        let bones: Vec<SourceBone> = nm_skeleton
            .bones
            .iter()
            .map(|b| SourceBone {
                name: b.name.clone(),
                parent: b.parent,
                position: b.parent_translation,
                rotation: b.parent_rotation,
                scale: b.parent_scale,
                flags: 0,
            })
            .collect();
        self.decode_for_skeleton(name, nm_skeleton, &bones, budget)
    }

    /// Decodes this clip into glTF-space [`Clip`] tracks mapped onto a model's `model_bones`.
    pub(crate) fn decode_for_skeleton(
        &self,
        name: &str,
        nm_skeleton: &NmSkeleton,
        model_bones: &[SourceBone],
        budget: &mut Budget,
    ) -> Result<Clip> {
        if model_bones.is_empty() || self.num_frames == 0 {
            return Ok(Clip {
                name: budget.copy(name)?,
                tracks: ClipTracks::default(),
            });
        }
        let frames = self.num_frames;
        model_bones
            .len()
            .checked_mul(frames)
            .filter(|&total| total <= MAX_BONE_FRAMES)
            .ok_or_else(|| malformed(WHAT, "vnmclip bone-frames exceed limit"))?;

        let by_name: HashMap<&str, usize> = nm_skeleton
            .bones
            .iter()
            .enumerate()
            .map(|(i, b)| (b.name.as_str(), i))
            .collect();
        let times: Vec<f32> = if frames <= 1 {
            vec![0.0]
        } else {
            let denom = (frames - 1) as f32;
            (0..frames)
                .map(|f| finite(self.duration * (f as f32 / denom)))
                .collect()
        };

        budget.slots::<Track>(model_bones.len())?;
        let mut tracks = Vec::with_capacity(model_bones.len());
        for bone in model_bones {
            let root = bone.parent.is_none();
            let Some(&nm_idx) = by_name
                .get(bone.name.as_str())
                .filter(|&&i| i < self.tracks.len())
            else {
                let (t, r) = bone_to_gltf(bone.position, bone.rotation, root);
                let s = [bone.scale; 3];
                tracks.push(constant_track(t, r, s, self.duration, frames > 1));
                continue;
            };
            let track_meta = &self.tracks[nm_idx];
            if frames == 1
                || (track_meta.rotation_static
                    && track_meta.translation_static
                    && track_meta.scale_static)
            {
                let (pos, rot, scale) = self.sample_track(nm_idx, 0)?;
                let (t, r) = bone_to_gltf(pos, rot, root);
                tracks.push(constant_track(t, r, [scale; 3], self.duration, frames > 1));
                continue;
            }
            budget.slots::<([f32; 4], [f32; 3], [f32; 3])>(frames)?;
            let mut rots = Vec::with_capacity(frames);
            let mut trans = Vec::with_capacity(frames);
            let mut scales = Vec::with_capacity(frames);
            for frame in 0..frames {
                let (pos, rot, scale) = self.sample_track(nm_idx, frame)?;
                let (t, r) = bone_to_gltf(pos, rot, root);
                rots.push(r);
                trans.push(t);
                scales.push([scale; 3]);
            }
            tracks.push(Track {
                rotation: reduce_keys(&times, &rots),
                translation: reduce_keys(&times, &trans),
                scale: reduce_keys(&times, &scales),
            });
        }

        Ok(Clip {
            name: budget.copy(name)?,
            tracks: ClipTracks {
                bones: tracks,
                morphs: Vec::new(),
            },
        })
    }
}

impl NmGraph {
    /// Reads a compiled `vnmgraph_c` resource within `budget`.
    pub fn read(resource: &Resource, budget: &mut Budget) -> Result<Self> {
        read_data(resource, "vnmgraph", budget, Self::from_data)
    }

    /// Reads an `NmGraph` from a decoded `DATA` tree within `budget`.
    pub fn from_data(data: &Value, budget: &mut Budget) -> Result<Self> {
        let variation_id = str_copy(data, "m_variationID", budget)?;
        let skeleton = str_copy(data, "m_skeleton", budget)?;
        let control_parameters =
            string_list(data.array("m_controlParameterIDs"), MAX_NODES, budget)?;
        let virtual_parameters =
            string_list(data.array("m_virtualParameterIDs"), MAX_NODES, budget)?;
        let node_paths = string_list(data.array("m_nodePaths"), MAX_NODES, budget)?;
        let raw_nodes = data.array("m_nodes");
        if raw_nodes.len() > MAX_NODES {
            return Err(malformed(
                WHAT,
                format!("vnmgraph node count {} exceeds limit", raw_nodes.len()),
            ));
        }
        budget.slots::<String>(raw_nodes.len())?;
        let mut node_classes = Vec::with_capacity(raw_nodes.len());
        for node in raw_nodes {
            node_classes.push(str_copy(node, "_class", budget)?);
        }
        Ok(Self {
            variation_id,
            skeleton,
            root_node_idx: data
                .get("m_nRootNodeIdx")
                .and_then(Value::as_i64)
                .and_then(|v| i32::try_from(v).ok())
                .unwrap_or(-1),
            control_parameters,
            virtual_parameters,
            node_paths,
            node_classes,
            resources: string_list(data.array("m_resources"), MAX_RESOURCES, budget)?,
            secondary_skeletons: string_list(
                data.array("m_supportedSecondarySkeletons"),
                MAX_RESOURCES,
                budget,
            )?,
        })
    }
}

impl NmVariation {
    /// Reads a compiled `vnmvar_c` resource within `budget`.
    pub fn read(resource: &Resource, budget: &mut Budget) -> Result<Self> {
        read_data(resource, "vnmvar", budget, Self::from_data)
    }

    /// Reads an `NmVariation` from a decoded `DATA` tree within `budget`.
    pub fn from_data(data: &Value, budget: &mut Budget) -> Result<Self> {
        let graph_definition = str_copy(data, "m_graphDefinition", budget)?;
        let dataset = data.get("m_dataSet").unwrap_or(&Value::Null);
        let variation_id = str_copy(dataset, "m_variationID", budget)?;
        let skeleton = str_copy(dataset, "m_skeleton", budget)?;
        let entries = dataset.array("m_data");
        if entries.len() > MAX_RESOURCES {
            return Err(malformed(
                WHAT,
                format!("vnmvar entry count {} exceeds limit", entries.len()),
            ));
        }
        let mut clip_resources = Vec::new();
        for entry in entries {
            for key in ["m_hAnimation", "m_hGraph", "m_hResource"] {
                if let Some(path) = entry.str_field(key).filter(|p| !p.is_empty()) {
                    budget.slots::<String>(1)?;
                    clip_resources.push(budget.copy(path)?);
                }
            }
        }
        Ok(Self {
            graph_definition,
            variation_id,
            skeleton,
            clip_resources,
        })
    }
}

/// Decodes a Source 2 AnimGraph2 48-bit smallest-three quantized quaternion (`[x, y, z, w]`).
pub(crate) fn decode_quaternion48(u0: u16, u1: u16, u2: u16) -> [f32; 4] {
    let largest = usize::from(((u0 >> 15) << 1) | (u1 >> 15));
    let unpack = |u: u16| (f32::from(u & 0x7fff) / 32767.0 * 2.0 - 1.0) * INV_SQRT_2;
    let vals = [unpack(u0), unpack(u1), unpack(u2)];
    let sq = vals[0] * vals[0] + vals[1] * vals[1] + vals[2] * vals[2];
    let mut missing = (1.0 - sq).max(0.0).sqrt();
    if (u2 >> 15) != 0 {
        missing = -missing;
    }
    let mut out = [0.0f32; 4];
    let mut vi = 0usize;
    for (i, slot) in out.iter_mut().enumerate() {
        if i == largest {
            *slot = missing;
        } else {
            *slot = vals[vi];
            vi += 1;
        }
    }
    unit_rotation(out).unwrap_or([0.0, 0.0, 0.0, 1.0])
}

fn read_data<T>(
    resource: &Resource,
    kind: &str,
    budget: &mut Budget,
    parse: fn(&Value, &mut Budget) -> Result<T>,
) -> Result<T> {
    let data = resource
        .data_in(budget)
        .ok_or_else(|| malformed(WHAT, format!("{kind} has no DATA")))??;
    parse(&data, budget)
}

fn str_copy(value: &Value, key: &str, budget: &mut Budget) -> Result<String> {
    budget.copy(value.str_field(key).unwrap_or_default())
}

fn bool_field(value: &Value, key: &str, default: bool) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(default)
}

fn reserve_pose_words(words: usize, budget: &mut Budget) -> Result<()> {
    if words > MAX_POSE_U16S {
        return Err(malformed(WHAT, "m_compressedPoseData exceeds limit"));
    }
    budget.slots::<u16>(words)
}

fn decode_pose_words(value: Option<&Value>, budget: &mut Budget) -> Result<Vec<u16>> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    if let Some(bytes) = value.as_blob() {
        if !bytes.len().is_multiple_of(2) {
            return Err(malformed(WHAT, "odd byte length in m_compressedPoseData"));
        }
        reserve_pose_words(bytes.len() / 2, budget)?;
        return Ok(bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| u16::from_le_bytes(pair))
            .collect());
    }
    let items = value.slice();
    if items.is_empty() {
        return Ok(Vec::new());
    }
    // KV3 text or array encodings may store raw bytes or u16 values directly.
    let fits_bytes = items.len().is_multiple_of(2)
        && items
            .iter()
            .all(|v| v.as_u64().is_some_and(|n| n <= u64::from(u8::MAX)));
    if fits_bytes {
        reserve_pose_words(items.len() / 2, budget)?;
        return Ok(items
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| {
                u16::from_le_bytes([
                    pair[0].as_u64().unwrap_or(0) as u8,
                    pair[1].as_u64().unwrap_or(0) as u8,
                ])
            })
            .collect());
    }
    reserve_pose_words(items.len(), budget)?;
    let mut words = Vec::with_capacity(items.len());
    for item in items {
        words.push(
            item.as_u64()
                .and_then(|v| u16::try_from(v).ok())
                .ok_or_else(|| malformed(WHAT, "invalid word in m_compressedPoseData"))?,
        );
    }
    Ok(words)
}

fn opt_transform8(poses: &[Value], i: usize) -> Result<([f32; 3], f32, [f32; 4])> {
    let Some(value) = poses.get(i) else {
        return Ok(([0.0; 3], 1.0, [0.0, 0.0, 0.0, 1.0]));
    };
    let f = read_f32_array::<8>(value)?;
    let rot = unit_rotation([f[4], f[5], f[6], f[7]]).unwrap_or([0.0, 0.0, 0.0, 1.0]);
    Ok(([f[0], f[1], f[2]], f[3], rot))
}

fn read_f32_array<const N: usize>(value: &Value) -> Result<[f32; N]> {
    let len = value.slice().len();
    if len != N {
        return Err(malformed(
            WHAT,
            format!("expected {N}-element vector, got {len}"),
        ));
    }
    value
        .f32_array()
        .ok_or_else(|| malformed(WHAT, "non-finite float in AnimGraph2 vector"))
}

fn opt_f32(value: Option<&Value>, default: f32) -> Result<f32> {
    match value {
        None => Ok(default),
        Some(v) => v
            .finite_f32()
            .ok_or_else(|| malformed(WHAT, "non-finite AnimGraph2 float")),
    }
}

fn string_list(items: &[Value], max: usize, budget: &mut Budget) -> Result<Vec<String>> {
    if items.len() > max {
        return Err(malformed(
            WHAT,
            format!("list length {} exceeds limit {max}", items.len()),
        ));
    }
    budget.slots::<String>(items.len())?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        out.push(budget.copy(item.as_str().unwrap_or_default())?);
    }
    Ok(out)
}

fn constant_track(
    translation: [f32; 3],
    rotation: [f32; 4],
    scale: [f32; 3],
    duration: f32,
    hold_end: bool,
) -> Track {
    let times = if hold_end && duration > 0.0 {
        vec![0.0, duration]
    } else {
        vec![0.0]
    };
    let n = times.len();
    Track {
        rotation: Keys {
            times: times.clone(),
            values: vec![rotation; n],
        },
        translation: Keys {
            times: times.clone(),
            values: vec![translation; n],
        },
        scale: Keys {
            times,
            values: vec![scale; n],
        },
    }
}

fn reduce_keys<const N: usize>(times: &[f32], values: &[[f32; N]]) -> Keys<N> {
    let mut out_t = Vec::new();
    let mut out_v = Vec::new();
    for i in 0..values.len() {
        let same_prev = i > 0 && values[i] == values[i - 1];
        let same_next = i + 1 < values.len() && values[i] == values[i + 1];
        if same_prev && same_next {
            continue;
        }
        out_t.push(times[i]);
        out_v.push(values[i]);
    }
    Keys {
        times: out_t,
        values: out_v,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kv3::parse_text;

    #[test]
    fn decoded_pose_vectors_reserve_only_the_slots_charged_to_the_budget() {
        let data = Value::object([
            ("m_nNumFrames", Value::from(5)),
            ("m_compressedPoseOffsets", Value::from_array([0; 5])),
            ("m_compressedPoseData", Value::from_array([256; 5])),
        ]);
        let mut budget = Budget::new(5 * (size_of::<usize>() + size_of::<u16>()));
        let clip = NmClip::from_data(&data, &mut budget).unwrap();
        assert_eq!(
            (clip.pose_offsets.capacity(), clip.pose_data.capacity()),
            (5, 5)
        );
    }

    #[test]
    fn malformed_tracks_report_invalid_quantization_before_invalid_offsets() {
        let doc = parse_text(
            br#"{m_nNumFrames = 1 m_trackCompressionSettings = [
                { m_nTrackReadOffset = -1 m_translationRangeX = { m_flRangeStart = "bad" } }
            ]}"#,
        )
        .unwrap();
        let error = NmClip::from_data(&doc.root, &mut Budget::default()).unwrap_err();
        assert_eq!(error.to_string(), "animgraph2: non-finite AnimGraph2 float");
    }

    #[test]
    fn malformed_pose_vectors_report_length_and_non_finite_components_separately() {
        for (data, expected) in [
            (
                Value::from_array([0.0; 3]),
                "animgraph2: expected 4-element vector, got 3",
            ),
            (
                Value::from_array([f32::INFINITY; 4]),
                "animgraph2: non-finite float in AnimGraph2 vector",
            ),
        ] {
            assert_eq!(
                read_f32_array::<4>(&data).unwrap_err().to_string(),
                expected
            );
        }
    }

    #[test]
    fn graph_and_variation_charge_identifiers_before_later_tables() {
        let graph = Value::object([
            ("m_variationID", Value::from("a")),
            ("m_nodes", Value::from_array([Value::Null])),
        ]);
        let variation = Value::object([
            ("m_graphDefinition", Value::from("a")),
            (
                "m_dataSet",
                Value::object([(
                    "m_data",
                    Value::from_array([Value::object([("m_hAnimation", "b")])]),
                )]),
            ),
        ]);
        let graph_error = NmGraph::from_data(&graph, &mut Budget::new(0)).unwrap_err();
        let variation_error = NmVariation::from_data(&variation, &mut Budget::new(0)).unwrap_err();
        for error in [graph_error, variation_error] {
            assert_eq!(
                error.to_string(),
                "reading: takes 17 bytes more than it may"
            );
        }
    }

    #[test]
    fn quaternion48_decodes_w_largest_and_non_w_largest_vectors() {
        // Real Pelvis sample from Deadlock rabbit idle clip: [-0.00149, 0.00153, -0.69507, 0.71894]
        let q = decode_quaternion48(0xbfdd, 0xc023, 0x0117);
        for (actual, expected) in q.into_iter().zip([-0.00149, 0.00153, -0.69507, 0.71894]) {
            assert!((actual - expected).abs() < 1e-4, "{q:?} vs {expected}");
        }
        // Largest = 0 (X = 1.0): u0 = 0x3fff (0.0), u1 = 0x3fff (0.0), u2 = 0x3fff (0.0)
        let qx = decode_quaternion48(0x3fff, 0x3fff, 0x3fff);
        assert!((qx[0] - 1.0).abs() < 1e-4, "{qx:?}");
    }

    #[test]
    fn nm_skeleton_clip_graph_and_variation_roundtrip_and_decode_pose() {
        let skel_doc = parse_text(
            br#"<!-- kv3 -->{
                m_ID = "test/test.vnmskel"
                m_boneIDs = ["root", "pelvis"]
                m_parentIndices = [-1, 0]
                m_parentSpaceReferencePose = [
                    [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
                    [10.0, 0.0, 20.0, 1.0, 0.0, 0.0, 0.0, 1.0],
                ]
                m_modelSpaceReferencePose = [
                    [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
                    [10.0, 0.0, 20.0, 1.0, 0.0, 0.0, 0.0, 1.0],
                ]
                m_numBonesToSampleAtLowLOD = 1
                m_bIsPropSkeleton = false
                m_secondarySkeletons = []
            }"#,
        )
        .unwrap();
        let skel = NmSkeleton::from_data(&skel_doc.root, &mut Budget::default()).unwrap();
        assert_eq!(skel.bones.len(), 2);
        assert_eq!(skel.bones[0].parent, None);
        assert_eq!(skel.bones[1].parent, Some(0));

        // 2 frames, bone 0 static, bone 1 dynamic rotation + translation (6 u16s per frame).
        let mut raw_bytes = Vec::new();
        for (u0, u1, u2, tx, ty, tz) in [
            (0xbfdd_u16, 0xc023_u16, 0x0117_u16, 0u16, 32768u16, 0u16),
            (
                0xbfdd_u16, 0xc023_u16, 0x0117_u16, 65535u16, 32768u16, 65535u16,
            ),
        ] {
            for w in [u0, u1, u2, tx, ty, tz] {
                raw_bytes.extend_from_slice(&w.to_le_bytes());
            }
        }
        let mut clip_root = parse_text(
            br#"<!-- kv3 -->{
                m_skeleton = "test/test.vnmskel"
                m_nNumFrames = 2
                m_flDuration = 0.5
                m_bIsAdditive = false
                m_compressedPoseOffsets = [0, 6]
                m_trackCompressionSettings = [
                    {
                        m_translationRangeX = { m_flRangeStart = 0.0 m_flRangeLength = 0.0 }
                        m_translationRangeY = { m_flRangeStart = 0.0 m_flRangeLength = 0.0 }
                        m_translationRangeZ = { m_flRangeStart = 0.0 m_flRangeLength = 0.0 }
                        m_scaleRange = { m_flRangeStart = 1.0 m_flRangeLength = 0.0 }
                        m_nTrackReadOffset = 0
                        m_constantRotation = [0.0, 0.0, 0.0, 1.0]
                        m_bIsRotationStatic = true
                        m_bIsTranslationStatic = true
                        m_bIsScaleStatic = true
                    },
                    {
                        m_translationRangeX = { m_flRangeStart = 0.0 m_flRangeLength = 10.0 }
                        m_translationRangeY = { m_flRangeStart = -1.0 m_flRangeLength = 2.0 }
                        m_translationRangeZ = { m_flRangeStart = 20.0 m_flRangeLength = 10.0 }
                        m_scaleRange = { m_flRangeStart = 1.0 m_flRangeLength = 0.0 }
                        m_nTrackReadOffset = 0
                        m_constantRotation = [0.0, 0.0, 0.0, 1.0]
                        m_bIsRotationStatic = false
                        m_bIsTranslationStatic = false
                        m_bIsScaleStatic = true
                    }
                ]
            }"#,
        )
        .unwrap()
        .root;
        if let Value::Object(ref mut map) = clip_root {
            map.insert("m_compressedPoseData", Value::Blob(raw_bytes));
        }
        let nm_clip = NmClip::from_data(&clip_root, &mut Budget::default()).unwrap();
        let clip = nm_clip
            .to_clip("idle", &skel, &mut Budget::default())
            .unwrap();
        assert_eq!(clip.name, "idle");
        assert_eq!(clip.tracks.len(), 2);
        assert_eq!(clip.tracks[1].translation.times, vec![0.0, 0.5]);
        assert!((clip.tracks[1].translation.values[0][2] - 20.0 * 0.0254).abs() < 1e-4);
        assert!((clip.tracks[1].translation.values[1][0] - 10.0 * 0.0254).abs() < 1e-4);

        let graph_doc = parse_text(
            br#"<!-- kv3 -->{
                m_variationID = "Default"
                m_skeleton = "test/test.vnmskel"
                m_nRootNodeIdx = 0
                m_controlParameterIDs = ["speed"]
                m_nodePaths = ["root"]
                m_nodes = [{ _class = "CNmClipNode::CDefinition" }]
                m_resources = ["test/idle.vnmclip"]
            }"#,
        )
        .unwrap();
        let graph = NmGraph::from_data(&graph_doc.root, &mut Budget::default()).unwrap();
        assert_eq!(graph.resources, vec!["test/idle.vnmclip"]);
        assert_eq!(graph.node_classes, vec!["CNmClipNode::CDefinition"]);

        let var_doc = parse_text(
            br#"<!-- kv3 -->{
                m_graphDefinition = "test/test.vnmgraph"
                m_dataSet = {
                    m_variationID = "Default"
                    m_skeleton = "test/test.vnmskel"
                    m_data = [{ _class = "CNmClipNode::CVariationData" m_hAnimation = "test/idle.vnmclip" }]
                }
            }"#,
        )
        .unwrap();
        let var = NmVariation::from_data(&var_doc.root, &mut Budget::default()).unwrap();
        assert_eq!(var.clip_resources, vec!["test/idle.vnmclip"]);
    }

    #[test]
    fn nm_clip_rejects_out_of_bounds_pose_offsets() {
        let doc = parse_text(
            br#"<!-- kv3 -->{
                m_skeleton = "test/test.vnmskel"
                m_nNumFrames = 1
                m_flDuration = 0.0
                m_compressedPoseOffsets = [0]
                m_compressedPoseData = [0, 0]
                m_trackCompressionSettings = [
                    {
                        m_nTrackReadOffset = 0
                        m_bIsRotationStatic = false
                        m_bIsTranslationStatic = true
                        m_bIsScaleStatic = true
                    }
                ]
            }"#,
        )
        .unwrap();
        assert!(NmClip::from_data(&doc.root, &mut Budget::default()).is_err());
    }

    #[test]
    fn nm_clip_samples_sequential_tracks_when_read_offsets_are_omitted() {
        let doc = parse_text(
            br#"<!-- kv3 -->{
                m_nNumFrames = 1
                m_compressedPoseOffsets = [0]
                m_compressedPoseData = [32768, 65535]
                m_trackCompressionSettings = [
                    { m_bIsScaleStatic = false m_scaleRange = { m_flRangeLength = 1 } },
                    { m_bIsScaleStatic = false m_scaleRange = { m_flRangeLength = 2 } }
                ]
            }"#,
        )
        .unwrap();
        let clip = NmClip::from_data(&doc.root, &mut Budget::default()).unwrap();
        assert_eq!(clip.sample_track(1, 0).unwrap().2, 3.0);
    }

    #[test]
    fn nm_clip_sampling_rejects_overflowing_track_range() {
        let doc = parse_text(
            br#"<!-- kv3 -->{
                m_nNumFrames = 1
                m_compressedPoseOffsets = [0]
                m_compressedPoseData = [0, 0, 0, 0, 0, 0]
                m_trackCompressionSettings = [{ m_bIsRotationStatic = false }]
            }"#,
        )
        .unwrap();
        let mut clip = NmClip::from_data(&doc.root, &mut Budget::default()).unwrap();
        clip.pose_offsets[0] = usize::MAX;
        let error = clip.sample_track(0, 0).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("pose track reads past pose data")
        );
    }

    #[test]
    fn nm_clip_sampling_rejects_out_of_range_static_frame() {
        let doc =
            parse_text(br#"<!-- kv3 -->{ m_nNumFrames = 1 m_trackCompressionSettings = [{}] }"#)
                .unwrap();
        let clip = NmClip::from_data(&doc.root, &mut Budget::default()).unwrap();
        let error = clip.sample_track(0, 1).unwrap_err();
        assert!(error.to_string().contains("no frame 1"));
    }
}
