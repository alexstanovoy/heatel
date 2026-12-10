//! Compiled models and standalone meshes in glTF's frame (Y up, metres; Source is Z up, inches).

mod rig;

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

pub(crate) use rig::bone_indices;
pub use rig::{AttachmentInfluence, ModelRig, WeightedAttachment};

use crate::budget::Budget;
use crate::coords::{
    SCALE, bone_to_gltf, bounds, finite, multiply, rotate, unit_rotation, valid_bone_scale,
};
use crate::error::{Error, Result, malformed};
use crate::face::{MorphSet, Target};
use crate::kv3::{self, Value};
use crate::resource::Resource;
use crate::source::Source;
use crate::vbib::{self, Buffer};
use crate::vertices::{InverseBind, Vertices, convert, convert_streams};
use crate::vpk::Vpk;

/// Cumulative decode budget for model data, including source buffers, converted vertices and
/// draw indices. Large multi-game environment models need space for several such streams.
const MAX_MODEL_BYTES: usize = 768 << 20;
/// Each draw owns a copy of its index range, even when many draws reference the same range.
const MAX_DRAW_INDEX_BYTES: usize = 128 << 20;

/// A model (`vmdl_c`): its skeleton, render meshes and skins, in glTF's frame (metres, Y up).
pub struct Model {
    /// The skeleton, parents before children.
    pub bones: Vec<Bone>,
    /// The render meshes.
    pub meshes: Vec<Mesh>,
    /// The skins: each a name and the materials it swaps in.
    pub material_groups: Vec<(String, Vec<String>)>,
    /// The attachments: named points the bones carry (`attach_attack1` where a missile leaves,
    /// `attach_hitloc` where one hits), each name once.
    pub attachments: Vec<Attachment>,
}

type LoadMesh<'a> = dyn FnMut(&str, &mut Budget) -> Result<Option<Vec<u8>>> + 'a;

/// An attachment's rest place, relative to the bone that carries it, in glTF's frame.
pub struct Attachment {
    /// Its name.
    pub name: String,
    /// The bone that carries it (its strongest influence), in [`Model::bones`]; none for the
    /// model's root.
    pub bone: Option<usize>,
    /// Translation from that bone.
    pub translation: [f32; 3],
    /// Rotation from that bone, `[x, y, z, w]`.
    pub rotation: [f32; 4],
}

/// Most attachments a model has; Dota's have up to a few dozen.
const MAX_ATTACHMENTS: usize = 256;

/// A bone's rest pose relative to its parent, in glTF's frame.
pub struct Bone {
    /// The bone's name.
    pub name: String,
    /// Its parent's index in [`Model::bones`]; none for a root.
    pub parent: Option<usize>,
    /// Translation from its parent.
    pub translation: [f32; 3],
    /// Rotation from its parent, `[x, y, z, w]`.
    pub rotation: [f32; 4],
    /// Uniform rest scale relative to the parent.
    pub scale: f32,
}

/// A render mesh: vertex buffers and the draw calls over them.
pub struct Mesh {
    /// The embedded mesh's name (`pudge_body_lod0`).
    pub name: String,
    /// Its vertex buffers.
    pub vertices: Vec<Vertices>,
    /// Its draw calls.
    pub primitives: Vec<Primitive>,
    /// Its morph set, when it has one (a face).
    pub morph: Option<MorphSet>,
    /// The morph targets of its vertex buffer, out of the morph set's atlas (filled by the
    /// export, which reads the atlas): the flexes that move a vertex.
    pub targets: Vec<Target>,
}

/// One draw call: triangles over one of the mesh's vertex buffers with one material.
pub struct Primitive {
    /// The index of its vertex buffer in [`Mesh::vertices`].
    pub vertices: usize,
    /// Triangle-list indices into that buffer.
    pub indices: Vec<u32>,
    /// The material's path (`materials/.../x.vmat`, without `_c`).
    pub material: String,
    /// The draw call's own tint and opacity, when it has them.
    pub tint: Option<[f32; 4]>,
}

impl Mesh {
    pub(crate) fn draws(&self) -> impl Iterator<Item = &Primitive> {
        self.primitives.iter().filter(|primitive| {
            !primitive.indices.is_empty()
                && self
                    .vertices
                    .get(primitive.vertices)
                    .is_some_and(|vertices| !vertices.is_empty())
        })
    }
}

impl Model {
    /// Where a named attachment stands in the model's rest pose, in glTF metres.
    pub fn attachment_position(&self, name: &str) -> Option<[f32; 3]> {
        let attachment = self.attachments.iter().find(|point| point.name == name)?;
        let mut position = attachment.translation;
        let mut parent = attachment.bone;
        for _ in 0..self.bones.len() {
            let Some(index) = parent else {
                break;
            };
            let bone = self.bones.get(index)?;
            if !valid_bone_scale(bone.scale) {
                return None;
            }
            position = rotate(
                unit_rotation(bone.rotation)?,
                position.map(|axis| axis * bone.scale),
            );
            for (coordinate, translation) in position.iter_mut().zip(bone.translation) {
                *coordinate += translation;
            }
            parent = bone.parent;
        }
        (parent.is_none() && position.iter().all(|value| value.is_finite())).then_some(position)
    }

    /// Reads a standalone `vmesh_c` or a `vmdl_c` with embedded geometry, skeleton and skins.
    /// Model geometry uses the authored default bodygroups in its most detailed LOD. The
    /// cumulative decode budget is 384 MiB. For external model meshes see [`crate::export_model`].
    pub fn read(resource: &Resource) -> Result<Self> {
        Self::read_in(resource, &mut Budget::with_limit("model", MAX_MODEL_BYTES))
    }

    /// Like [`read`](Self::read), charging decoded KV3 blocks, buffers and vertices to `budget`.
    pub fn read_in(resource: &Resource, budget: &mut Budget) -> Result<Self> {
        let (data, ctrl) = Self::decode_blocks(resource, budget)?;
        let selection = MeshSelection::new(&data, None);
        Self::read_parts(resource, &data, &ctrl, selection, None, budget)
    }

    /// The union of the hitboxes of the model's default hitbox set (else its first set), in the
    /// model's own Source space (inches) with the skeleton at rest. `None` for a model that has
    /// no hitboxes.
    pub fn hitbox_bounds(resource: &Resource) -> Result<Option<[[f32; 3]; 2]>> {
        Self::union_of_hitboxes(resource, default_hitboxes)
    }

    /// Like [`hitbox_bounds`](Self::hitbox_bounds) for the hitbox set named `set`: `None` when the
    /// model has no such set, or none of its hitboxes stands on a bone of the model.
    pub fn hitbox_set_bounds(resource: &Resource, set: &str) -> Result<Option<[[f32; 3]; 2]>> {
        Self::union_of_hitboxes(resource, |data| {
            named_hitboxes(data, set).unwrap_or_default()
        })
    }

    fn union_of_hitboxes(
        resource: &Resource,
        hitboxes_of: impl Fn(&Value) -> Vec<Hitbox>,
    ) -> Result<Option<[[f32; 3]; 2]>> {
        let mut budget = Budget::with_limit("model hitboxes", MAX_MODEL_BYTES);
        let data = resource
            .data_in(&mut budget)
            .ok_or_else(|| malformed("model", "no DATA"))??;
        let bones = source_skeleton(&data, &mut budget)?;
        for document in resource.kv3_blocks_in(b"MDAT", &mut budget) {
            let hitboxes = hitboxes_of(&document?.root);
            if let Some(bounds) = hitbox_union(&bones, &hitboxes) {
                return Ok(Some(bounds));
            }
        }
        Ok(None)
    }

    /// Reads the most detailed embedded meshes for a caller that selects bodygroups itself.
    pub fn read_all_bodygroups(resource: &Resource) -> Result<Self> {
        let mut budget = Budget::with_limit("model", MAX_MODEL_BYTES);
        let (data, ctrl) = Self::decode_blocks(resource, &mut budget)?;
        let selection = MeshSelection {
            group_defaults: None,
            ..MeshSelection::new(&data, None)
        };
        Self::read_parts(resource, &data, &ctrl, selection, None, &mut budget)
    }

    pub(crate) fn decode_blocks(
        resource: &Resource,
        budget: &mut Budget,
    ) -> Result<(Value, Value)> {
        let data = resource
            .data_in(budget)
            .ok_or_else(|| malformed("model", "no DATA"))??;
        let ctrl = resource
            .kv3_in(b"CTRL", budget)
            .transpose()?
            .map_or(Value::Null, |document| document.root);
        Ok((data, ctrl))
    }

    pub(crate) fn read_from_in(
        src: &(impl Source + ?Sized),
        packages: &[&Vpk],
        path: &str,
        budget: &mut Budget,
    ) -> Result<Self> {
        let bytes = crate::export::read_from_in(src, packages, path, budget)?;
        let resource = Resource::parse_in(&bytes, budget)?;
        let (data, ctrl) = Self::decode_blocks(&resource, budget)?;
        Self::read_parts(
            &resource,
            &data,
            &ctrl,
            MeshSelection::new(&data, None),
            Some(&mut |path, budget| {
                crate::export::read_from_in(src, packages, path, budget).map(Some)
            }),
            budget,
        )
    }

    pub(crate) fn read_parts(
        resource: &Resource,
        data: &Value,
        ctrl: &Value,
        selection: MeshSelection<'_>,
        mut load_mesh: Option<&mut LoadMesh<'_>>,
        budget: &mut Budget,
    ) -> Result<Self> {
        let mut draw_budget = Budget::with_limit("model draw indices", MAX_DRAW_INDEX_BYTES);
        let mut meshes = Vec::new();
        let mut attachments = Vec::new();
        if is_mesh_data(data) {
            budget.slots::<Mesh>(1)?;
            let name = budget.copy(data.str_field("m_name").unwrap_or_default())?;
            meshes.push(read_standalone(
                resource,
                data,
                name,
                None,
                budget,
                &mut draw_budget,
            )?);
            add_attachments(data, &[], &mut attachments, budget)?;
            return Ok(Self {
                bones: Vec::new(),
                meshes,
                material_groups: Vec::new(),
                attachments,
            });
        }
        let references = data.array("m_refMeshes");
        if matches!(ctrl, Value::Null)
            && data.get("m_refMeshes").is_none()
            && data.get("m_modelSkeleton").is_none()
        {
            return Err(malformed("model", "no CTRL or render mesh DATA"));
        }
        if matches!(ctrl, Value::Null)
            && load_mesh.is_none()
            && referenced_meshes(references).next().is_some()
        {
            return Err(malformed(
                "model",
                "referenced meshes require mounted packages",
            ));
        }
        let bones = skeleton(data, budget)?;
        let remap = Remap::read(data, bones.len(), budget)?;
        for (i, embedded) in ctrl.array("embedded_meshes").iter().enumerate() {
            let index = number(embedded, &["m_nMeshIndex", "mesh_index"])
                .and_then(|index| usize::try_from(index).ok())
                .unwrap_or(i);
            if !selection.includes(index, embedded_name(embedded)) {
                continue;
            }
            budget.slots::<Mesh>(1)?;
            let (mut mesh, mesh_data) = read_embedded(
                resource,
                embedded,
                remap.of(index),
                budget,
                &mut draw_budget,
            )?;
            if mesh.morph.is_none()
                && let Some(loader) = load_mesh.as_deref_mut()
            {
                mesh.morph = read_external_morph(&mesh_data, loader, budget)?;
            }
            add_attachments(&mesh_data, &bones, &mut attachments, budget)?;
            meshes.push(mesh);
        }
        if let Some(load_mesh) = load_mesh {
            for (index, path) in referenced_meshes(references) {
                let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
                let name = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
                if !selection.includes(index, name) {
                    continue;
                }
                if let Some((mesh, mesh_data)) = read_referenced(
                    path,
                    name,
                    remap.of(index),
                    load_mesh,
                    budget,
                    &mut draw_budget,
                )? {
                    add_attachments(&mesh_data, &bones, &mut attachments, budget)?;
                    meshes.push(mesh);
                }
            }
        }
        let material_groups = read_material_groups(data, budget)?;
        Ok(Self {
            bones,
            meshes,
            material_groups,
            attachments,
        })
    }
}

/// A hitbox as the model's mesh data states it: the bone that carries it and its box in that
/// bone's space.
struct Hitbox {
    bone: String,
    min: [f32; 3],
    max: [f32; 3],
}

/// The hitboxes of a mesh data block's set named `default`, else of its first set.
fn default_hitboxes(data: &Value) -> Vec<Hitbox> {
    named_hitboxes(data, "default")
        .or_else(|| data.array("m_hitboxsets").first().map(hitboxes_of_set))
        .unwrap_or_default()
}

/// The hitboxes of a mesh data block's set named `name`; `None` when it has no such set.
fn named_hitboxes(data: &Value, name: &str) -> Option<Vec<Hitbox>> {
    let set = data.array("m_hitboxsets").iter().find(|set| {
        set.get("value")
            .and_then(|value| value.str_field("m_name"))
            .is_some_and(|set_name| set_name == name)
    })?;
    Some(hitboxes_of_set(set))
}

fn hitboxes_of_set(set: &Value) -> Vec<Hitbox> {
    let value = set.get("value").unwrap_or(set);
    value
        .array("m_HitBoxes")
        .iter()
        .filter_map(|hitbox| {
            Some(Hitbox {
                bone: hitbox.str_field("m_sBoneName")?.to_owned(),
                min: floats::<3>(hitbox.get("m_vMinBounds")).ok()?,
                max: floats::<3>(hitbox.get("m_vMaxBounds")).ok()?,
            })
        })
        .collect()
}

/// The bounds of every hitbox carried into the model's space by its bone at rest.
fn hitbox_union(bones: &[SourceBone], hitboxes: &[Hitbox]) -> Option<[[f32; 3]; 2]> {
    // Parents come before their children, so each bone's place in the model is its parent's
    // place carrying its own rest pose.
    let mut places: Vec<([f32; 3], [f32; 4], f32)> = Vec::with_capacity(bones.len());
    for bone in bones {
        let (origin, turn, scale) = bone
            .parent
            .and_then(|parent| places.get(parent).copied())
            .unwrap_or(([0.0; 3], [0.0, 0.0, 0.0, 1.0], 1.0));
        let offset = rotate(turn, bone.position.map(|value| value * scale));
        places.push((
            std::array::from_fn(|axis| origin[axis] + offset[axis]),
            multiply(turn, bone.rotation),
            scale * bone.scale,
        ));
    }
    let mut corners = Vec::with_capacity(hitboxes.len() * 8);
    for hitbox in hitboxes {
        // A hitbox on a bone the model lacks has nothing to stand on and is left out.
        let Some(index) = bones.iter().position(|bone| bone.name == hitbox.bone) else {
            continue;
        };
        let (origin, turn, scale) = places[index];
        for corner in 0..8 {
            let local: [f32; 3] = std::array::from_fn(|axis| {
                let bound = if corner >> axis & 1 == 0 {
                    hitbox.min[axis]
                } else {
                    hitbox.max[axis]
                };
                bound * scale
            });
            let carried = rotate(turn, local);
            corners.push(std::array::from_fn(|axis| origin[axis] + carried[axis]));
        }
    }
    bounds(&corners)
}

fn mask(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_i64().map(|bits| bits as u64))
}

/// Older NTRO schemas store byte-valued masks as one blob. Each byte belongs to one mesh slot.
fn mask_at(field: &Value, index: usize) -> Option<u64> {
    if let Some(bytes) = field.as_blob() {
        bytes.get(index).copied().map(u64::from)
    } else {
        field.slice().get(index).and_then(mask)
    }
}

pub(crate) struct MeshSelection<'a> {
    lod_masks: &'a Value,
    lod_bit: u64,
    group_masks: &'a Value,
    group_defaults: Option<u64>,
    names: Option<&'a [&'a str]>,
}

impl<'a> MeshSelection<'a> {
    pub(crate) fn new(data: &'a Value, names: Option<&'a [&'a str]>) -> Self {
        let lod_masks = data.get("m_refLODGroupMasks").unwrap_or(&Value::Null);
        let lods = if let Some(bytes) = lod_masks.as_blob() {
            u64::from(bytes.iter().fold(0, |all, &bits| all | bits))
        } else {
            lod_masks
                .slice()
                .iter()
                .filter_map(mask)
                .fold(0, |all, bits| all | bits)
        };
        Self {
            lod_masks,
            lod_bit: lods & lods.wrapping_neg(),
            group_masks: data.get("m_refMeshGroupMasks").unwrap_or(&Value::Null),
            group_defaults: data.get("m_nDefaultMeshGroupMask").and_then(mask),
            names,
        }
    }

    fn includes(&self, index: usize, name: &str) -> bool {
        if mask_at(self.lod_masks, index).is_some_and(|bits| bits & self.lod_bit == 0) {
            return false;
        }
        if let Some(names) = self.names {
            return names.contains(&name);
        }
        self.group_defaults.is_none_or(|defaults| {
            mask_at(self.group_masks, index).is_none_or(|bits| bits == 0 || bits & defaults != 0)
        })
    }
}

fn referenced_meshes(values: &[Value]) -> impl Iterator<Item = (usize, &str)> {
    values.iter().enumerate().filter_map(|(i, value)| {
        value
            .as_str()
            .filter(|name| !name.is_empty())
            .map(|name| (i, name))
    })
}

impl Model {
    /// Swaps every draw call's material for the one skin `group` lists where the default skin
    /// (the first group) lists the call's; a call whose material is not in the default skin keeps it.
    pub fn use_material_group(&mut self, group: &str) -> Result<()> {
        let (Some((_, default)), Some((_, skin))) = (
            self.material_groups.first(),
            self.material_groups.iter().find(|(name, _)| name == group),
        ) else {
            return Err(malformed("model", format!("no material group {group:?}")));
        };
        for primitive in self.meshes.iter_mut().flat_map(|m| &mut m.primitives) {
            let place = default.iter().position(|m| *m == primitive.material);
            if let Some(material) = place.and_then(|i| skin.get(i)) {
                primitive.material.clone_from(material);
            }
        }
        Ok(())
    }
}

/// The first of `keys` present as an integer (newer and older models name fields differently).
fn number(value: &Value, keys: &[&str]) -> Option<i64> {
    keys.iter()
        .find_map(|k| value.get(k).and_then(Value::as_i64))
}

/// Per mesh, the model bones its vertex bone indices stand for.
struct Remap {
    starts: Vec<i64>,
    table: Vec<Option<u16>>,
}

impl Remap {
    fn read(data: &Value, bones: usize, budget: &mut Budget) -> Result<Self> {
        let starts = data.array("m_remappingTableStarts");
        budget.slots::<i64>(starts.len())?;
        let starts = starts
            .iter()
            .map(|value| value.as_i64().unwrap_or(-1))
            .collect();
        let source = data.array("m_remappingTable");
        budget.slots::<Option<u16>>(source.len())?;
        let table = source
            .iter()
            .map(|bone| {
                bone.as_u64()
                    .and_then(|bone| u16::try_from(bone).ok())
                    .filter(|&bone| usize::from(bone) < bones)
            })
            .collect();
        Ok(Self { starts, table })
    }

    fn of(&self, i: usize) -> Option<&[Option<u16>]> {
        let start = usize::try_from(*self.starts.get(i)?).ok()?;
        let end = self
            .starts
            .get(i.checked_add(1)?)
            .and_then(|&e| usize::try_from(e).ok())
            .unwrap_or(self.table.len());
        self.table.get(start..end)
    }
}

/// A bone's rest pose relative to its parent as the model stores it (Source's frame, inches).
#[derive(Debug, Clone, PartialEq)]
pub struct SourceBone {
    /// Bone name shared by the base model and its wearables.
    pub name: String,
    /// Index of the parent in skeleton order, or none for a root.
    pub parent: Option<usize>,
    /// Rest translation in inches.
    pub position: [f32; 3],
    /// Rest rotation quaternion in XYZW order.
    pub rotation: [f32; 4],
    /// Uniform rest scale.
    pub scale: f32,
    /// Source's model bone flags.
    pub flags: u64,
}

/// The model skeleton of DATA's `m_modelSkeleton`, in bone order. A parent index that does not
/// come before its bone makes the bone a root.
pub(crate) fn source_skeleton(data: &Value, budget: &mut Budget) -> Result<Vec<SourceBone>> {
    let skeleton = data.get("m_modelSkeleton");
    let get = |key| skeleton.map_or(&[][..], |s| s.array(key));
    let (names, parents) = (get("m_boneName"), get("m_nParent"));
    let (positions, rotations) = (get("m_bonePosParent"), get("m_boneRotParent"));
    let scales = get("m_boneScaleParent");
    let flags = get("m_nFlag");
    if !scales.is_empty() && scales.len() != names.len() {
        return Err(malformed(
            "model",
            "the rest scales and bone names have different lengths",
        ));
    }
    budget.slots::<SourceBone>(names.len())?;
    let mut bones = Vec::with_capacity(names.len());
    for (i, name) in names.iter().enumerate() {
        let parent = parents
            .get(i)
            .and_then(Value::as_i64)
            .and_then(|p| usize::try_from(p).ok())
            .filter(|&p| p < i);
        let scale = scales
            .get(i)
            .map_or(Some(1.0), |value| value.as_f64().map(|value| value as f32))
            .filter(|scale| valid_bone_scale(*scale))
            .ok_or_else(|| malformed("model", format!("bone {i} has an invalid rest scale")))?;
        let rotation =
            unit_rotation(floats::<4>(rotations.get(i))?).unwrap_or([0.0, 0.0, 0.0, 1.0]);
        bones.push(SourceBone {
            name: budget.copy(name.as_str().unwrap_or_default())?,
            parent,
            position: floats::<3>(positions.get(i))?,
            rotation,
            scale,
            flags: flags.get(i).and_then(Value::as_u64).unwrap_or(0),
        });
    }
    Ok(bones)
}

fn skeleton(data: &Value, budget: &mut Budget) -> Result<Vec<Bone>> {
    Ok(source_skeleton(data, budget)?
        .into_iter()
        .map(|bone| {
            let (translation, rotation) =
                bone_to_gltf(bone.position, bone.rotation, bone.parent.is_none());
            Bone {
                name: bone.name,
                parent: bone.parent,
                translation,
                rotation,
                scale: bone.scale,
            }
        })
        .collect())
}

fn read_material_groups(data: &Value, budget: &mut Budget) -> Result<Vec<(String, Vec<String>)>> {
    let raw = data.array("m_materialGroups");
    budget.slots::<(String, Vec<String>)>(raw.len())?;
    let mut groups = Vec::with_capacity(raw.len());
    for group in raw {
        let name = budget.copy(group.str_field("m_name").unwrap_or_default())?;
        let mats = group.array("m_materials");
        budget.slots::<String>(mats.len())?;
        let mut materials = Vec::with_capacity(mats.len());
        for material in mats.iter().filter_map(Value::as_str) {
            materials.push(budget.copy(material)?);
        }
        groups.push((name, materials));
    }
    Ok(groups)
}

pub(crate) fn floats<const N: usize>(value: Option<&Value>) -> Result<[f32; N]> {
    let items = value.map_or(&[][..], Value::slice);
    let mut out = [0.0; N];
    if items.len() != N {
        return Err(malformed(
            "model",
            format!("a bone vector of {}", items.len()),
        ));
    }
    for (o, v) in out.iter_mut().zip(items) {
        *o = finite(v.as_f64().unwrap_or(0.0) as f32);
    }
    Ok(out)
}

/// The attachments of a mesh's data block (`m_attachments`) that `out` lacks, carried by the
/// strongest influence of each.
fn add_attachments(
    data: &Value,
    bones: &[Bone],
    out: &mut Vec<Attachment>,
    budget: &mut Budget,
) -> Result<()> {
    for entry in data.array("m_attachments") {
        let value = entry.get("value").unwrap_or(entry);
        let name = value.str_field("m_name").unwrap_or_default();
        if name.is_empty() || out.iter().any(|a| a.name == name) {
            continue;
        }
        if out.len() == MAX_ATTACHMENTS {
            return Err(malformed("model", "more attachments than any model has"));
        }
        let names = value.array("m_influenceNames");
        let weights = value.array("m_influenceWeights");
        let count = value.usize_field("m_nInfluences").unwrap_or(1);
        let strongest = (0..count.min(names.len()).max(1))
            .max_by(|&a, &b| {
                let weight = |i: usize| weights.get(i).and_then(Value::as_f64).unwrap_or(1.0);
                weight(a).total_cmp(&weight(b)).then(b.cmp(&a))
            })
            .unwrap_or(0);
        let bone_name = names
            .get(strongest)
            .and_then(Value::as_str)
            .unwrap_or_default();
        let bone = bones
            .iter()
            .position(|b| !bone_name.is_empty() && b.name == bone_name);
        let offset = floats::<3>(value.array("m_vInfluenceOffsets").get(strongest))?;
        let turn = floats::<4>(value.array("m_vInfluenceRotations").get(strongest))?;
        let (translation, rotation) = bone_to_gltf(offset, turn, bone.is_none());
        budget.slots::<Attachment>(1)?;
        out.push(Attachment {
            name: budget.copy(name)?,
            bone,
            translation,
            rotation,
        });
    }
    Ok(())
}

/// An embedded mesh and its decoded MDAT, whose attachments belong to the enclosing model.
fn read_embedded(
    resource: &Resource,
    embedded: &Value,
    joints: Option<&[Option<u16>]>,
    budget: &mut Budget,
    draw_budget: &mut Budget,
) -> Result<(Mesh, Value)> {
    let name = budget.copy(embedded_name(embedded))?;
    let block = |keys: &[&str]| {
        number(embedded, keys)
            .and_then(|i| usize::try_from(i).ok())
            .and_then(|i| resource.blocks().get(i))
    };
    let buffers = match block(&["m_nVBIBBlock", "vbib_block"]) {
        Some(vbib) => vbib::from_vbib(resource.bytes(vbib)?, budget)?,
        None => described_buffers(resource, embedded, budget)?,
    };
    let data = block(&["m_nDataBlock", "data_block"])
        .ok_or_else(|| malformed("model", format!("mesh {name} has no data block")))?;
    let data = kv3::decode_in(resource.bytes(data)?, budget)?.root;
    let mut mesh = build_mesh(&data, name, buffers, joints, budget, draw_budget)?;
    let atlas = embedded
        .str_field("morph_texture")
        .filter(|atlas| !atlas.is_empty());
    if let Some(set) = block(&["m_nMorphBlock", "morph_block"]) {
        let mrph = kv3::decode_in(resource.bytes(set)?, budget)?.root;
        let atlas = atlas.or_else(|| {
            mrph.str_field("m_pTextureAtlas")
                .filter(|atlas| !atlas.is_empty())
        });
        if let Some(atlas) = atlas {
            mesh.morph = Some(MorphSet::read_in(&mrph, atlas, budget)?);
        }
    }
    Ok((mesh, data))
}

fn compiled_path<'a>(path: &'a str, budget: &mut Budget) -> Result<Cow<'a, str>> {
    if path.ends_with("_c") {
        Ok(Cow::Borrowed(path))
    } else {
        budget.string_of(path.len().saturating_add(2))?;
        Ok(Cow::Owned(format!("{path}_c")))
    }
}

fn read_external_morph(
    mesh_data: &Value,
    load_mesh: &mut LoadMesh<'_>,
    budget: &mut Budget,
) -> Result<Option<MorphSet>> {
    let Some(path) = mesh_data
        .str_field("m_morphSet")
        .filter(|path| !path.is_empty())
    else {
        return Ok(None);
    };
    let path = compiled_path(path, budget)?;
    let bytes = match load_mesh(&path, budget) {
        Ok(Some(bytes)) => bytes,
        Ok(None) | Err(Error::NotFound(_)) => return Ok(None),
        Err(err) => return Err(err),
    };
    let resource = Resource::parse_in(&bytes, budget)?;
    let Some(morph_data) = resource.data_in(budget) else {
        return Ok(None);
    };
    let morph_data = morph_data?;
    let Some(atlas) = morph_data
        .str_field("m_pTextureAtlas")
        .filter(|atlas| !atlas.is_empty())
    else {
        return Ok(None);
    };
    MorphSet::read_in(&morph_data, atlas, budget).map(Some)
}

fn embedded_name(embedded: &Value) -> &str {
    embedded
        .str_field("m_Name")
        .or_else(|| embedded.str_field("name"))
        .unwrap_or_default()
}

fn read_standalone(
    resource: &Resource,
    data: &Value,
    name: String,
    joints: Option<&[Option<u16>]>,
    budget: &mut Budget,
    draw_budget: &mut Budget,
) -> Result<Mesh> {
    let buffers = if let Some(block) = resource.block(b"VBIB").or_else(|| resource.block(b"MBUF")) {
        vbib::from_vbib(block, budget)?
    } else {
        described_buffers(resource, data, budget)?
    };
    build_mesh(data, name, buffers, joints, budget, draw_budget)
}

fn is_mesh_data(data: &Value) -> bool {
    data.get("m_sceneObjects")
        .and_then(Value::as_array)
        .is_some()
}

fn read_referenced(
    path: &str,
    name: &str,
    joints: Option<&[Option<u16>]>,
    load_mesh: &mut LoadMesh<'_>,
    budget: &mut Budget,
    draw_budget: &mut Budget,
) -> Result<Option<(Mesh, Value)>> {
    let path = compiled_path(path, budget)?;
    let Some(bytes) = load_mesh(&path, budget)? else {
        return Ok(None);
    };
    let resource = Resource::parse_in(&bytes, budget)?;
    let data = resource
        .data_in(budget)
        .ok_or_else(|| malformed("model", format!("{path} has no mesh DATA")))??;
    if !is_mesh_data(&data) {
        return Err(malformed(
            "model",
            format!("{path} has no mesh scene objects"),
        ));
    }
    budget.slots::<Mesh>(1)?;
    let name = budget.copy(name)?;
    let mut mesh = read_standalone(&resource, &data, name, joints, budget, draw_budget)?;
    if mesh.morph.is_none() {
        mesh.morph = read_external_morph(&data, load_mesh, budget)?;
    }
    Ok(Some((mesh, data)))
}

fn build_mesh(
    data: &Value,
    name: String,
    (vertex_buffers, index_buffers): (Vec<Buffer>, Vec<Buffer>),
    joints: Option<&[Option<u16>]>,
    budget: &mut Budget,
    draw_budget: &mut Budget,
) -> Result<Mesh> {
    let skeleton = data.get("m_skeleton").unwrap_or(&Value::Null);
    let weight_count = skeleton.usize_field("m_nBoneWeightCount").unwrap_or(0);
    let active_joints = joints.filter(|_| weight_count > 0);
    let calls = data
        .array("m_sceneObjects")
        .iter()
        .flat_map(|object| object.array("m_drawCalls"));
    let call_count = calls.clone().count();
    budget.slots::<(Vec<(usize, usize)>, usize)>(call_count)?;
    let mut call_bindings = Vec::with_capacity(call_count);
    for call in calls.clone() {
        call_bindings.push(bound_vertex_buffers(call, budget)?);
    }
    let simple = call_bindings
        .iter()
        .all(|bindings| matches!(bindings.as_slice(), &[(_, 0)]))
        && vertex_buffers
            .iter()
            .all(|buffer| buffer.count == 0 || buffer.field("POSITION", 0).is_some());

    let (mut vertices, vertex_counts, call_vertices): (Vec<Vertices>, Vec<usize>, Vec<usize>) =
        if simple {
            budget.slots::<(Vertices, usize)>(vertex_buffers.len())?;
            let vertices = vertex_buffers
                .iter()
                .map(|b| convert(b, active_joints, weight_count, budget))
                .collect::<Result<Vec<_>>>()?;
            let counts = vertex_buffers.iter().map(|b| b.count).collect();
            let indices = call_bindings.iter().map(|b| b[0].0).collect();
            (vertices, counts, indices)
        } else if call_count == 0 {
            let positioned = vertex_buffers
                .iter()
                .filter(|b| b.count == 0 || b.field("POSITION", 0).is_some());
            budget.slots::<(Vertices, usize)>(positioned.clone().count())?;
            let counts = positioned.clone().map(|b| b.count).collect();
            let vertices = positioned
                .map(|b| convert(b, active_joints, weight_count, budget))
                .collect::<Result<Vec<_>>>()?;
            (vertices, counts, Vec::new())
        } else {
            let mut slots = HashMap::<&[(usize, usize)], usize>::new();
            let mut vertices = Vec::new();
            let mut counts = Vec::new();
            let mut mapped = Vec::with_capacity(call_bindings.len());
            for bindings in &call_bindings {
                if let Some(&slot) = slots.get(bindings.as_slice()) {
                    mapped.push(slot);
                    continue;
                }
                // Insert in draw order so map iteration cannot affect mesh layout.
                budget.slots::<(&[(usize, usize)], usize)>(2)?;
                budget.slots::<(Vertices, usize)>(1)?;
                let slot = vertices.len();
                let resolved = resolve_bound_buffers(bindings, &vertex_buffers, budget)?;
                let refs: Vec<&Buffer> = resolved.iter().map(Cow::as_ref).collect();
                counts.push(refs.first().map_or(0, |b| b.count));
                vertices.push(convert_streams(&refs, active_joints, weight_count, budget)?);
                slots.insert(bindings.as_slice(), slot);
                mapped.push(slot);
            }
            (vertices, counts, mapped)
        };

    if let Some(joints) = joints
        && vertices.iter().any(|buffer| buffer.skin.is_some())
        && let Some(binds) = mesh_inverse_binds(skeleton, joints, budget)?
    {
        for buffer in vertices.iter_mut().filter(|buffer| buffer.skin.is_some()) {
            buffer.inverse_bind_matrices = Some(Arc::clone(&binds));
        }
    }
    budget.slots::<Vec<u32>>(index_buffers.len())?;
    let index_lists = index_buffers
        .iter()
        .map(|b| {
            budget.slots::<u32>(b.count)?;
            b.indices()
        })
        .collect::<Result<Vec<_>>>()?;
    budget.slots::<Primitive>(call_count)?;
    let mut primitives = Vec::with_capacity(call_count);
    for (call, vertex_slot) in calls.zip(call_vertices) {
        primitives.push(draw_call(
            call,
            vertex_slot,
            &index_lists,
            &vertex_counts,
            budget,
            draw_budget,
        )?);
    }
    Ok(Mesh {
        name,
        vertices,
        primitives,
        morph: None,
        targets: Vec::new(),
    })
}

fn bound_vertex_buffers(call: &Value, budget: &mut Budget) -> Result<Vec<(usize, usize)>> {
    let slot = call.get("m_vertexBuffers");
    if let Some(array) = slot.and_then(Value::as_array)
        && !array.is_empty()
    {
        budget.slots::<(usize, usize)>(array.len())?;
        return Ok(array
            .iter()
            .map(|entry| {
                (
                    entry.usize_field("m_hBuffer").unwrap_or(0),
                    entry.usize_field("m_nBindOffsetBytes").unwrap_or(0),
                )
            })
            .collect());
    }
    budget.slots::<(usize, usize)>(1)?;
    let handle = slot.and_then(|s| s.usize_field("m_hBuffer")).unwrap_or(0);
    let offset = slot
        .and_then(|s| s.usize_field("m_nBindOffsetBytes"))
        .unwrap_or(0);
    Ok(vec![(handle, offset)])
}

fn resolve_bound_buffers<'a>(
    bindings: &[(usize, usize)],
    vertex_buffers: &'a [Buffer],
    budget: &mut Budget,
) -> Result<Vec<Cow<'a, Buffer>>> {
    budget.slots::<(Cow<'a, Buffer>, &Buffer)>(bindings.len())?;
    let mut resolved = Vec::with_capacity(bindings.len());
    for &(handle, bind_offset) in bindings {
        let buffer = vertex_buffers
            .get(handle)
            .ok_or_else(|| malformed("draw call", format!("no vertex buffer {handle}")))?;
        if bind_offset == 0 {
            resolved.push(Cow::Borrowed(buffer));
            continue;
        }
        if buffer.stride == 0 || !bind_offset.is_multiple_of(buffer.stride) {
            return Err(malformed(
                "draw call",
                format!("vertex buffer {handle} misaligned bind offset {bind_offset}"),
            ));
        }
        let first = bind_offset / buffer.stride;
        if first > buffer.count {
            return Err(malformed(
                "draw call",
                format!("vertex buffer {handle} bind offset past end"),
            ));
        }
        let slice = buffer
            .data
            .get(bind_offset..)
            .ok_or_else(|| malformed("draw call", format!("vertex buffer {handle} offset")))?;
        budget.slots::<vbib::Field>(buffer.fields.len())?;
        for field in &buffer.fields {
            budget.string_of(field.semantic.len())?;
        }
        resolved.push(Cow::Owned(Buffer {
            count: buffer.count - first,
            stride: buffer.stride,
            fields: buffer.fields.clone(),
            data: budget.bytes_of(slice)?,
        }));
    }
    Ok(resolved)
}

fn mesh_inverse_binds(
    skeleton: &Value,
    joints: &[Option<u16>],
    budget: &mut Budget,
) -> Result<Option<Arc<[InverseBind]>>> {
    let bones = skeleton.array("m_bones");
    let legacy = skeleton.array("m_invBindPose");
    let matrix_count = if bones.is_empty() {
        legacy.len()
    } else {
        bones.len()
    };
    let authored = joints
        .iter()
        .take(matrix_count)
        .enumerate()
        .filter_map(|(index, &joint)| {
            let joint = joint?;
            let matrix = if bones.is_empty() {
                legacy.get(index)?
            } else {
                bones.get(index)?.get("m_invBindPose")?
            };
            Some((joint, matrix))
        })
        .filter(|(_, matrix)| !matches!(matrix.unflagged(), Value::Null));
    let count = authored.clone().count();
    if count == 0 {
        return Ok(None);
    }
    budget.slots::<InverseBind>(count.saturating_mul(2))?;
    budget.slots::<usize>(2)?; // Arc reference counts.
    let mut binds = Vec::with_capacity(count);
    for (joint, value) in authored {
        let m = value.f32_array::<12>().ok_or_else(|| {
            malformed("model", format!("joint {joint}: invalid inverse bind pose"))
        })?;
        // Map glTF vertices back to Source axes before applying the row-major 3×4
        // transform. Its output is in bone space, so only translation changes units.
        let matrix = [
            m[1],
            m[5],
            m[9],
            0.0,
            m[2],
            m[6],
            m[10],
            0.0,
            m[0],
            m[4],
            m[8],
            0.0,
            m[3] * SCALE,
            m[7] * SCALE,
            m[11] * SCALE,
            1.0,
        ];
        binds.push(InverseBind { joint, matrix });
    }
    Ok(Some(Arc::from(binds)))
}

fn described_buffers(
    resource: &Resource,
    description: &Value,
    budget: &mut Budget,
) -> Result<(Vec<Buffer>, Vec<Buffer>)> {
    Ok((
        buffers(resource, description.array("m_vertexBuffers"), true, budget)?,
        buffers(resource, description.array("m_indexBuffers"), false, budget)?,
    ))
}

fn buffers(
    resource: &Resource,
    list: &[Value],
    vertex: bool,
    budget: &mut Budget,
) -> Result<Vec<Buffer>> {
    list.iter()
        .map(|desc| vbib::from_ctrl(resource, desc, vertex, budget))
        .collect()
}

/// A draw call: its indices (a copy of its range of the index buffer, charged to `budget`),
/// vertex buffer, material and tint.
fn draw_call(
    call: &Value,
    vertices: usize,
    index_lists: &[Vec<u32>],
    vertex_counts: &[usize],
    budget: &mut Budget,
    draw_budget: &mut Budget,
) -> Result<Primitive> {
    let field = |key| {
        call.usize_field(key)
            .ok_or_else(|| malformed("draw call", format!("no {key}")))
    };
    let handle = |key: &str| {
        let slot = call.get(key);
        let slot = slot
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .or(slot);
        slot.and_then(|s| s.usize_field("m_hBuffer")).unwrap_or(0)
    };
    if let Some(kind) = call.get("m_nPrimitiveType").and_then(Value::as_str)
        && kind != "RENDER_PRIM_TRIANGLES"
    {
        return Err(malformed("draw call", format!("primitive {kind}")));
    }
    let (start, count, base) = (
        field("m_nStartIndex")?,
        field("m_nIndexCount")?,
        field("m_nBaseVertex")?,
    );
    let vertex_count = *vertex_counts
        .get(vertices)
        .ok_or_else(|| malformed("draw call", format!("no vertex buffer {vertices}")))?;
    let all = index_lists
        .get(handle("m_indexBuffer"))
        .ok_or_else(|| malformed("draw call", "no index buffer"))?;
    let range = start
        .checked_add(count)
        .and_then(|end| all.get(start..end))
        .ok_or_else(|| malformed("draw call", "indices past the buffer"))?;
    let bytes = std::mem::size_of_val(range);
    draw_budget.bytes(bytes)?;
    budget.bytes(bytes)?;
    let mut indices = Vec::with_capacity(range.len());
    for &i in range {
        let vertex = base
            .checked_add(i as usize)
            .filter(|&v| v < vertex_count)
            .and_then(|vertex| u32::try_from(vertex).ok());
        let vertex = vertex.ok_or_else(|| {
            malformed(
                "draw call",
                format!("vertex {i} + {base} of {vertex_count}"),
            )
        })?;
        indices.push(vertex);
    }
    let material = ["m_material", "m_pMaterial"]
        .iter()
        .find_map(|k| call.get(k).and_then(Value::as_str))
        .unwrap_or_default();
    let tint = call.get("m_vTintColor").map(|t| {
        let rgb = t.slice();
        let c = |i: usize| finite(rgb.get(i).and_then(Value::as_f64).unwrap_or(0.0) as f32);
        let alpha = call.get("m_flAlpha").and_then(Value::as_f64).unwrap_or(1.0);
        [c(0), c(1), c(2), finite(alpha as f32)]
    });
    Ok(Primitive {
        vertices,
        indices,
        material: budget.copy(material)?,
        tint,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bone(name: &str, parent: Option<usize>, rotation: [f32; 4]) -> SourceBone {
        SourceBone {
            name: name.to_owned(),
            parent,
            position: [0.0; 3],
            rotation,
            scale: 1.0,
            flags: 0,
        }
    }

    #[test]
    fn hitbox_union_turns_a_y_up_box_into_a_z_up_one_by_the_root_bone() {
        let quarter_about_x = std::f32::consts::FRAC_1_SQRT_2;
        let bones = [
            bone("root", None, [quarter_about_x, 0.0, 0.0, quarter_about_x]),
            bone("tower", Some(0), [0.0, 0.0, 0.0, 1.0]),
        ];
        let hitboxes = [Hitbox {
            bone: "tower".to_owned(),
            min: [-63.0, 18.0, -46.0],
            max: [62.0, 249.0, 47.0],
        }];
        let [min, max] = hitbox_union(&bones, &hitboxes).expect("a hitbox on a known bone");
        let near = |value: f32, expected: f32| (value - expected).abs() < 1e-3;
        assert!(near(min[2], 18.0) && near(max[2], 249.0), "{min:?} {max:?}");
        assert!(near(min[0], -63.0) && near(max[0], 62.0), "{min:?} {max:?}");
        assert!(near(min[1], -47.0) && near(max[1], 46.0), "{min:?} {max:?}");
    }

    #[test]
    fn hitbox_union_leaves_out_a_hitbox_whose_bone_the_model_lacks() {
        let bones = [bone("root", None, [0.0, 0.0, 0.0, 1.0])];
        let on = |name: &str, max: f32| Hitbox {
            bone: name.to_owned(),
            min: [0.0; 3],
            max: [max; 3],
        };
        let hitboxes = [on("missing", 100.0), on("root", 1.0)];
        assert_eq!(hitbox_union(&bones, &hitboxes), Some([[0.0; 3], [1.0; 3]]));
    }

    fn hitbox_sets() -> Value {
        let text = br#"<!-- kv3 encoding:text:version{e21c7f3c-8a33-41c5-9977-a76d3a32aa0d} format:generic:version{7412167c-06e9-4698-aff2-e63eb59037e7} -->
        {
            m_hitboxsets =
            [
                { key = "default", value = { m_name = "default", m_HitBoxes = [
                    { m_sBoneName = "root", m_vMinBounds = [ 0.0, 0.0, 0.0 ], m_vMaxBounds = [ 1.0, 1.0, 1.0 ] } ] } },
                { key = "select_low", value = { m_name = "select_low", m_HitBoxes = [
                    { m_sBoneName = "root", m_vMinBounds = [ -5.0, -5.0, 0.0 ], m_vMaxBounds = [ 5.0, 5.0, 9.0 ] } ] } },
            ]
        }"#;
        kv3::parse_text(text).expect("a hitbox set list").root
    }

    #[test]
    fn named_hitboxes_finds_the_set_by_its_name_and_none_for_an_absent_one() {
        let data = hitbox_sets();
        let low = named_hitboxes(&data, "select_low").expect("the set is there");
        assert_eq!(low.len(), 1);
        assert_eq!(low[0].max, [5.0, 5.0, 9.0]);
        assert!(named_hitboxes(&data, "select_high").is_none());
    }

    #[test]
    fn default_hitboxes_takes_the_default_set_even_when_another_comes_first() {
        let data = hitbox_sets();
        assert_eq!(default_hitboxes(&data)[0].max, [1.0, 1.0, 1.0]);
    }

    #[test]
    fn hitbox_union_is_none_when_no_hitbox_names_a_bone() {
        let bones = [bone("root", None, [0.0, 0.0, 0.0, 1.0])];
        let hitboxes = [Hitbox {
            bone: "missing".to_owned(),
            min: [0.0; 3],
            max: [1.0; 3],
        }];
        assert_eq!(hitbox_union(&bones, &hitboxes), None);
    }

    fn model() -> Model {
        let call = |material: &str| Primitive {
            vertices: 0,
            indices: Vec::new(),
            material: material.to_owned(),
            tint: None,
        };
        Model {
            bones: Vec::new(),
            meshes: vec![Mesh {
                name: "m".to_owned(),
                vertices: Vec::new(),
                primitives: vec![call("a.vmat"), call("kept.vmat")],
                morph: None,
                targets: Vec::new(),
            }],
            material_groups: vec![
                ("default".to_owned(), vec!["a.vmat".to_owned()]),
                ("1".to_owned(), vec!["b.vmat".to_owned()]),
            ],
            attachments: Vec::new(),
        }
    }

    #[test]
    fn a_skin_swaps_the_materials_the_default_skin_lists_and_no_other() {
        let mut model = model();
        model.use_material_group("1").unwrap();
        let used: Vec<&str> = model.meshes[0]
            .primitives
            .iter()
            .map(|p| p.material.as_str())
            .collect();
        assert_eq!(used, ["b.vmat", "kept.vmat"]);
    }

    #[test]
    fn a_skin_the_model_lacks_is_an_error() {
        assert!(model().use_material_group("9").is_err());
    }
}

#[cfg(test)]
mod attachment_tests {
    use super::*;

    fn model(rotation: [f32; 4], parent: Option<usize>) -> Model {
        Model {
            bones: vec![
                Bone {
                    name: "root".into(),
                    parent,
                    translation: [4.0, 0.0, 0.0],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: 1.0,
                },
                Bone {
                    name: "child".into(),
                    parent: Some(0),
                    translation: [0.0, 3.0, 0.0],
                    rotation,
                    scale: 1.0,
                },
            ],
            meshes: Vec::new(),
            material_groups: Vec::new(),
            attachments: vec![Attachment {
                name: "socket".into(),
                bone: Some(1),
                translation: [1.0, 0.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            }],
        }
    }

    #[test]
    fn an_attachment_walks_the_bones_without_scaling_by_quaternion_length() {
        let model = model([0.0, 0.0, 2.0, 2.0], None);
        let position = model.attachment_position("socket").unwrap();
        for (actual, expected) in position.into_iter().zip([4.0, 4.0, 0.0]) {
            assert!((actual - expected).abs() < 1e-5, "{position:?}");
        }
        assert!(model.attachment_position("absent").is_none());
    }

    #[test]
    fn a_rest_attachment_inherits_the_authored_bone_scale() {
        use crate::kv3::Object;
        let object = |fields: Vec<(&str, Value)>| {
            let mut object = Object::default();
            for (key, value) in fields {
                object.push(key.into(), value);
            }
            Value::Object(object)
        };
        let floats =
            |values: &[f64]| Value::Array(values.iter().copied().map(Value::Float).collect());
        let data = object(vec![(
            "m_modelSkeleton",
            object(vec![
                (
                    "m_boneName",
                    Value::Array(vec![Value::String("root".into())]),
                ),
                ("m_nParent", Value::Array(vec![Value::Int(-1)])),
                (
                    "m_bonePosParent",
                    Value::Array(vec![floats(&[0.0, 0.0, 0.0])]),
                ),
                (
                    "m_boneRotParent",
                    Value::Array(vec![floats(&[0.0, 0.0, 0.0, 1.0])]),
                ),
                ("m_boneScaleParent", floats(&[2.5])),
            ]),
        )]);
        let mut model = model([0.0, 0.0, 0.0, 1.0], None);
        model.bones = skeleton(&data, &mut Budget::default()).unwrap();
        model.attachments[0].bone = Some(0);
        let position = model.attachment_position("socket").unwrap();
        let length = position
            .into_iter()
            .map(|value| value * value)
            .sum::<f32>()
            .sqrt();
        assert!(
            (length - 2.5).abs() < 1e-5,
            "world socket distance {length}"
        );
    }

    #[test]
    fn invalid_attachment_chains_refuse_a_world_position() {
        for bad in [
            model([0.0, 0.0, 0.0, 1.0], Some(1)),
            model([0.0, 0.0, 0.0, 1.0], Some(2)),
            model([0.0, 0.0, f32::INFINITY, 1.0], None),
        ] {
            assert_eq!(bad.attachment_position("socket"), None);
        }
    }

    #[test]
    fn split_vertex_streams_merge_draw_bound_buffers_into_one_vertex_set() {
        use crate::kv3::Object;
        use crate::vbib::{
            Buffer, Field, R8G8B8A8_UINT, R8G8B8A8_UNORM, R32G32_FLOAT, R32G32B32_FLOAT,
        };

        let obj = |entries: Vec<(&str, Value)>| {
            let mut map = Object::new();
            for (k, v) in entries {
                map.push(k.into(), v);
            }
            Value::Object(map)
        };
        let mut pos_data = Vec::new();
        for p in [[0.0f32, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 10.0, 0.0]] {
            for c in p {
                pos_data.extend_from_slice(&c.to_le_bytes());
            }
        }
        let vb0 = Buffer {
            count: 3,
            stride: 12,
            fields: vec![Field {
                semantic: "POSITION".into(),
                index: 0,
                format: R32G32B32_FLOAT,
                offset: 0,
            }],
            data: pos_data,
        };
        let mut attr_data = Vec::new();
        for i in 0..3u8 {
            // NORMAL (12B) + TEXCOORD0 (8B) + BLENDINDICES (4B) + BLENDWEIGHT (4B) = 28B
            for c in [0.0f32, 0.0, 1.0] {
                attr_data.extend_from_slice(&c.to_le_bytes());
            }
            for c in [f32::from(i) * 0.5, 0.25f32] {
                attr_data.extend_from_slice(&c.to_le_bytes());
            }
            attr_data.extend_from_slice(&[0, 0, 0, 0]);
            attr_data.extend_from_slice(&[255, 0, 0, 0]);
        }
        let vb1 = Buffer {
            count: 3,
            stride: 28,
            fields: vec![
                Field {
                    semantic: "NORMAL".into(),
                    index: 0,
                    format: R32G32B32_FLOAT,
                    offset: 0,
                },
                Field {
                    semantic: "TEXCOORD".into(),
                    index: 0,
                    format: R32G32_FLOAT,
                    offset: 12,
                },
                Field {
                    semantic: "BLENDINDICES".into(),
                    index: 0,
                    format: R8G8B8A8_UINT,
                    offset: 20,
                },
                Field {
                    semantic: "BLENDWEIGHT".into(),
                    index: 0,
                    format: R8G8B8A8_UNORM,
                    offset: 24,
                },
            ],
            data: attr_data,
        };
        let ib = Buffer {
            count: 3,
            stride: 2,
            fields: Vec::new(),
            data: [0u16, 1, 2]
                .into_iter()
                .flat_map(u16::to_le_bytes)
                .collect(),
        };
        let data = obj(vec![
            (
                "m_skeleton",
                obj(vec![("m_nBoneWeightCount", Value::Int(1))]),
            ),
            (
                "m_sceneObjects",
                Value::Array(vec![obj(vec![(
                    "m_drawCalls",
                    Value::Array(vec![obj(vec![
                        (
                            "m_vertexBuffers",
                            Value::Array(vec![
                                obj(vec![
                                    ("m_hBuffer", Value::Int(0)),
                                    ("m_nBindOffsetBytes", Value::Int(0)),
                                ]),
                                obj(vec![
                                    ("m_hBuffer", Value::Int(1)),
                                    ("m_nBindOffsetBytes", Value::Int(0)),
                                ]),
                            ]),
                        ),
                        ("m_indexBuffer", obj(vec![("m_hBuffer", Value::Int(0))])),
                        ("m_nStartIndex", Value::Int(0)),
                        ("m_nIndexCount", Value::Int(3)),
                        ("m_nBaseVertex", Value::Int(0)),
                        ("m_material", Value::String("test.vmat".into())),
                    ])]),
                )])]),
            ),
        ]);
        let mesh = build_mesh(
            &data,
            "split".into(),
            (vec![vb0, vb1], vec![ib]),
            Some(&[Some(0)]),
            &mut Budget::default(),
            &mut Budget::default(),
        )
        .unwrap();
        assert_eq!(mesh.vertices.len(), 1);
        let v = &mesh.vertices[0];
        assert_eq!(v.positions.len(), 3);
        assert_eq!(v.normals.as_ref().map(Vec::len), Some(3));
        assert_eq!(v.uvs.len(), 1);
        assert_eq!(v.uvs[0].len(), 3);
        assert!(v.skin.is_some());
        assert_eq!(mesh.primitives[0].vertices, 0);
    }

    #[test]
    fn vertex_bindings_count_toward_model_budget() {
        let data = crate::kv3::parse_text(
            br#"<!-- kv3 -->{
                m_sceneObjects = [{ m_drawCalls = [{
                    m_vertexBuffers = [{ m_hBuffer = 0 }, { m_hBuffer = 0 }],
                    m_indexBuffer = { m_hBuffer = 0 },
                    m_nStartIndex = 0, m_nIndexCount = 0, m_nBaseVertex = 0
                }] }]
            }"#,
        )
        .unwrap();
        let empty_buffer = || Buffer {
            count: 0,
            stride: 2,
            fields: Vec::new(),
            data: Vec::new(),
        };
        let error = build_mesh(
            &data.root,
            "empty".into(),
            (vec![empty_buffer()], vec![empty_buffer()]),
            None,
            &mut Budget::new(
                size_of::<Vertices>() + size_of::<Primitive>() + size_of::<Vec<u32>>(),
            ),
            &mut Budget::default(),
        )
        .err()
        .expect("vertex binding allocations must fit the model budget");
        assert!(error.to_string().contains("bytes more than it may"));
    }

    #[test]
    fn unbound_positionless_auxiliary_stream_is_not_kept_as_empty_vertex_buffer() {
        use crate::kv3::Object;
        use crate::vbib::{Buffer, Field, R32G32_FLOAT, R32G32B32_FLOAT};

        let obj = |entries: Vec<(&str, Value)>| {
            let mut map = Object::new();
            for (k, v) in entries {
                map.push(k.into(), v);
            }
            Value::Object(map)
        };
        let vb0 = Buffer {
            count: 3,
            stride: 12,
            fields: vec![Field {
                semantic: "POSITION".into(),
                index: 0,
                format: R32G32B32_FLOAT,
                offset: 0,
            }],
            data: vec![0u8; 36],
        };
        let vb1 = Buffer {
            count: 3,
            stride: 8,
            fields: vec![Field {
                semantic: "TEXCOORD".into(),
                index: 3,
                format: R32G32_FLOAT,
                offset: 0,
            }],
            data: vec![0u8; 24],
        };
        let ib = Buffer {
            count: 3,
            stride: 2,
            fields: Vec::new(),
            data: [0u16, 1, 2]
                .into_iter()
                .flat_map(u16::to_le_bytes)
                .collect(),
        };
        let data = obj(vec![(
            "m_sceneObjects",
            Value::Array(vec![obj(vec![(
                "m_drawCalls",
                Value::Array(vec![obj(vec![
                    (
                        "m_vertexBuffers",
                        Value::Array(vec![obj(vec![
                            ("m_hBuffer", Value::Int(0)),
                            ("m_nBindOffsetBytes", Value::Int(0)),
                        ])]),
                    ),
                    ("m_indexBuffer", obj(vec![("m_hBuffer", Value::Int(0))])),
                    ("m_nStartIndex", Value::Int(0)),
                    ("m_nIndexCount", Value::Int(3)),
                    ("m_nBaseVertex", Value::Int(0)),
                ])]),
            )])]),
        )]);
        let mesh = build_mesh(
            &data,
            "aux".into(),
            (vec![vb0, vb1], vec![ib]),
            None,
            &mut Budget::default(),
            &mut Budget::default(),
        )
        .unwrap();
        assert_eq!(mesh.vertices.len(), 1);
        assert_eq!(mesh.vertices[0].positions.len(), 3);
    }

    #[test]
    fn multi_vb_mesh_slices_morph_targets_per_vertex_buffer_in_glb() {
        use crate::face::{Flex, MorphSet, Target};
        use crate::gltf::{GltfOptions, write_glb};
        use std::collections::HashMap;

        let vb = |n: usize| Vertices {
            positions: vec![[0.0, 0.0, 0.0]; n],
            normals: Some(vec![[0.0, 1.0, 0.0]; n]),
            ..Vertices::default()
        };
        let morph = MorphSet::read(
            &crate::kv3::parse_text(
                br#"<!-- kv3 -->{
                    m_nWidth = 4
                    m_nHeight = 2
                    m_bundleTypes = ["MORPH_BUNDLE_TYPE_POSITION_SPEED"]
                    m_morphDatas = []
                    m_FlexDesc = [{ m_szFacs = "grin" }]
                    m_FlexControllers = []
                    m_FlexRules = []
                }"#,
            )
            .unwrap()
            .root,
            "test_vmorf.vtex",
        )
        .unwrap();
        let mesh = Mesh {
            name: "imp".into(),
            vertices: vec![vb(3), vb(3)],
            primitives: vec![
                Primitive {
                    vertices: 0,
                    indices: vec![0, 1, 2],
                    material: String::new(),
                    tint: None,
                },
                Primitive {
                    vertices: 1,
                    indices: vec![0, 1, 2],
                    material: String::new(),
                    tint: None,
                },
            ],
            morph: Some(morph),
            targets: vec![Target {
                desc: 0,
                positions: vec![
                    [0.0, 0.0, 0.0],
                    [0.0, 0.0, 0.0],
                    [0.0, 0.0, 0.0],
                    [0.1, 0.0, 0.0],
                    [0.2, 0.0, 0.0],
                    [0.3, 0.0, 0.0],
                ],
                normals: vec![[0.0, 0.0, 0.0]; 6],
            }],
        };
        let model = Model {
            bones: Vec::new(),
            meshes: vec![mesh],
            material_groups: Vec::new(),
            attachments: Vec::new(),
        };
        let materials = HashMap::new();
        let uri = |p: &str| p.to_owned();
        let opts = GltfOptions {
            name: "imp",
            meshes: None,
            skeleton: false,
            materials: &materials,
            texture_uri: &uri,
            clips: &[],
            generator: "test",
        };
        let (glb, _) = write_glb(&model, &opts).unwrap();
        assert!(glb.starts_with(b"glTF"));
        let jlen = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        let doc: serde_json::Value = serde_json::from_slice(&glb[20..20 + jlen]).unwrap();
        let prims = doc["meshes"][0]["primitives"].as_array().unwrap();
        assert_eq!(prims.len(), 2);
        assert_eq!(prims[0]["targets"].as_array().unwrap().len(), 1);
        assert_eq!(prims[1]["targets"].as_array().unwrap().len(), 1);
        let acc0 = prims[0]["targets"][0]["POSITION"].as_u64().unwrap() as usize;
        let acc1 = prims[1]["targets"][0]["POSITION"].as_u64().unwrap() as usize;
        assert_ne!(acc0, acc1);
        assert_eq!(doc["accessors"][acc0]["count"], 3);
        assert_eq!(doc["accessors"][acc1]["count"], 3);
        let _ = Flex::default();
    }

    #[test]
    fn standalone_mesh_resolves_external_vmorf_and_texture_atlas() {
        let vmorf_data = br#"<!-- kv3 -->{
            m_nWidth = 4
            m_nHeight = 4
            m_bundleTypes = ["MORPH_BUNDLE_TYPE_POSITION_SPEED"]
            m_morphDatas = []
            m_pTextureAtlas = "models/test/imp_vmorf.vtex"
            m_FlexDesc = [{ m_szFacs = "smile" }]
            m_FlexControllers = []
            m_FlexRules = []
        }"#;
        let mut vmorf_res = Vec::new();
        let header_size = 16u32 + 12;
        let total = header_size + vmorf_data.len() as u32;
        vmorf_res.extend_from_slice(&total.to_le_bytes());
        vmorf_res.extend_from_slice(&12u16.to_le_bytes());
        vmorf_res.extend_from_slice(&0u16.to_le_bytes());
        vmorf_res.extend_from_slice(&8u32.to_le_bytes());
        vmorf_res.extend_from_slice(&1u32.to_le_bytes());
        vmorf_res.extend_from_slice(b"DATA");
        vmorf_res.extend_from_slice(&8u32.to_le_bytes());
        vmorf_res.extend_from_slice(&(vmorf_data.len() as u32).to_le_bytes());
        vmorf_res.extend_from_slice(vmorf_data);

        let mesh_data =
            crate::kv3::parse_text(br#"<!-- kv3 -->{ m_morphSet = "models/test/imp.vmorf" }"#)
                .unwrap()
                .root;
        let mut requested = Vec::new();
        let mut loader = |path: &str, _budget: &mut Budget| {
            requested.push(path.to_owned());
            Ok(Some(vmorf_res.clone()))
        };
        let morph = read_external_morph(&mesh_data, &mut loader, &mut Budget::default())
            .unwrap()
            .expect("external morph set");
        assert_eq!(requested, vec!["models/test/imp.vmorf_c"]);
        assert_eq!(morph.atlas, "models/test/imp_vmorf.vtex");
        assert_eq!(morph.flex.descs, vec!["smile"]);
    }
}
