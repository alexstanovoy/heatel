//! Compiled models and standalone meshes in glTF's frame (Y up, metres; Source is Z up, inches).

mod rig;

use std::sync::Arc;

pub(crate) use rig::bone_indices;
pub use rig::{AttachmentInfluence, ModelRig, WeightedAttachment, default_wearables};

use crate::budget::Budget;
use crate::coords::{SCALE, bone_to_gltf, finite, rotate, unit_rotation, valid_bone_scale};
use crate::error::{Result, malformed};
use crate::face::{MorphSet, Target};
use crate::kv3::{self, Value};
use crate::resource::Resource;
use crate::source::Source;
use crate::vbib::{self, Buffer};
use crate::vertices::{InverseBind, Vertices, convert};
use crate::vpk::Vpk;

/// Cumulative decode budget for model data, including source buffers, converted vertices and
/// draw indices. Large Dota environment models need space for several such streams.
const MAX_MODEL_BYTES: usize = 384 << 20;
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
        Self::read_parts(resource, &data, &ctrl, None, None, budget)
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
            None,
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
        names: Option<&[&str]>,
        load_mesh: Option<&mut LoadMesh<'_>>,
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
        let selected = MeshSelection::new(data, names);
        let remap = Remap::read(data, bones.len(), budget)?;
        for (i, embedded) in ctrl.array("embedded_meshes").iter().enumerate() {
            let index = number(embedded, &["m_nMeshIndex", "mesh_index"])
                .and_then(|index| usize::try_from(index).ok())
                .unwrap_or(i);
            if !selected.includes(index, embedded_name(embedded)) {
                continue;
            }
            budget.slots::<Mesh>(1)?;
            let (mesh, mesh_data) = read_embedded(
                resource,
                embedded,
                remap.of(index),
                budget,
                &mut draw_budget,
            )?;
            add_attachments(&mesh_data, &bones, &mut attachments, budget)?;
            meshes.push(mesh);
        }
        if let Some(load_mesh) = load_mesh {
            for (index, path) in referenced_meshes(references) {
                let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
                let name = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
                if !selected.includes(index, name) {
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

struct MeshSelection<'a> {
    lod_masks: &'a Value,
    lod_bit: u64,
    group_masks: &'a Value,
    group_defaults: Option<u64>,
    names: Option<&'a [&'a str]>,
}

impl<'a> MeshSelection<'a> {
    fn new(data: &'a Value, names: Option<&'a [&'a str]>) -> Self {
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
    if let (Some(set), Some(atlas)) = (block(&["m_nMorphBlock", "morph_block"]), atlas) {
        mesh.morph = Some(MorphSet::read_in(
            &kv3::decode_in(resource.bytes(set)?, budget)?.root,
            atlas,
            budget,
        )?);
    }
    Ok((mesh, data))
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
    let compiled;
    let path = if path.ends_with("_c") {
        path
    } else {
        budget.string_of(path.len().saturating_add(2))?;
        compiled = format!("{path}_c");
        &compiled
    };
    let Some(bytes) = load_mesh(path, budget)? else {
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
    let mesh = read_standalone(&resource, &data, name, joints, budget, draw_budget)?;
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
    budget.slots::<Vertices>(vertex_buffers.len())?;
    let mut vertices = vertex_buffers
        .iter()
        .map(|b| convert(b, joints.filter(|_| weight_count > 0), weight_count, budget))
        .collect::<Result<Vec<_>>>()?;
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
    let mut primitives = Vec::new();
    for object in data.array("m_sceneObjects") {
        for call in object.array("m_drawCalls") {
            primitives.push(draw_call(
                call,
                &index_lists,
                &vertex_buffers,
                budget,
                draw_budget,
            )?);
        }
    }
    Ok(Mesh {
        name,
        vertices,
        primitives,
        morph: None,
        targets: Vec::new(),
    })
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
    index_lists: &[Vec<u32>],
    vertex_buffers: &[Buffer],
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
    let vertices = handle("m_vertexBuffers");
    let vertex_count = vertex_buffers
        .get(vertices)
        .ok_or_else(|| malformed("draw call", format!("no vertex buffer {vertices}")))?
        .count;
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
    budget.slots::<Primitive>(1)?;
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
}
