//! Writes a [`Model`] as binary glTF (`.glb`): one node per render mesh (`<model>.<mesh>`); with a skeleton, a root node named after the model
//! holding the bones, the attachments they carry and one skin over all of them; textures as images next to the file.
//! Each mesh's `extras.render_bounds` retains its `min` and `max` in glTF metres.
//!
//! A face mesh's flexes are its morph targets (position and normal deltas), named in the mesh's
//! `extras.targetNames`; how their weights follow the flex controllers is in `extras.flex`:
//! `descs` (the mesh's flexes by name), `targets` (the flex of each morph target),
//! `controllers` (`[name, min, max]`) and `rules` (`[flex, [[op, data?]...]]`, with ops `const`,
//! `fetch1`, `fetch2`, `add`, `sub`, `mul`, `div`, `neg`, `max`, `min` as [`Op`](crate::face::Op)).
//!
//! The model's types are public, so the writer checks what it is given before writing: a model
//! glTF cannot say (an index past its vertices, a bone parented after itself, a number that is
//! not finite, attributes of unequal lengths) or one past 1 GiB is an error, never a
//! panic or a file a glTF loader refuses.

mod morph;

use std::collections::HashMap;

use serde_json::{Value as Json, json};

use crate::anim::{Clip, Keys};
use crate::budget::Budget;
use crate::coords::{max_ordered, min_ordered, multiply, rotate, valid_bone_scale};
use crate::error::{Result, malformed};
use crate::export::ExportedTexture;
use crate::material::{Images, Material, convert, extensions_used};
use crate::model::{Mesh, Model};
use crate::vertices::{Attribute, InverseBind, Vertices};

pub(crate) const FLOAT: u32 = 5126;
pub(crate) const UNSIGNED_SHORT: u32 = 5123;
pub(crate) const UNSIGNED_INT: u32 = 5125;
pub(crate) const ARRAY_BUFFER: u32 = 34962;
pub(crate) const ELEMENT_ARRAY_BUFFER: u32 = 34963;
/// Largest `.glb` written; the install's largest model makes ~10 MB.
const MAX_GLB: usize = 1 << 30;
/// JSON bytes counted per accessor, view, node or channel besides its names.
const JSON_ITEM: usize = 256;

/// Shared binary buffer, `bufferViews`, and `accessors` builder used by model and world exporters.
#[derive(Default)]
pub(crate) struct GltfBuffer {
    pub(crate) bin: Vec<u8>,
    pub(crate) views: Vec<Json>,
    pub(crate) accessors: Vec<Json>,
}

impl GltfBuffer {
    pub(crate) fn push_accessor(
        &mut self,
        bytes: &[u8],
        target: Option<u32>,
        component: u32,
        count: usize,
        kind: &str,
    ) -> usize {
        let at = self.bin.len().next_multiple_of(4);
        self.bin.resize(at, 0);
        self.bin.extend_from_slice(bytes);
        let mut view = json!({ "buffer": 0, "byteOffset": at, "byteLength": bytes.len() });
        if let Some(target) = target {
            view["target"] = json!(target);
        }
        self.views.push(view);
        self.accessors.push(json!({
            "bufferView": self.views.len() - 1,
            "componentType": component,
            "count": count,
            "type": kind,
        }));
        self.accessors.len() - 1
    }

    pub(crate) fn push_f32_slice(
        &mut self,
        values: &[f32],
        count: usize,
        kind: &str,
        target: Option<u32>,
    ) -> usize {
        let bytes: Vec<u8> = values.iter().flat_map(|f| f.to_le_bytes()).collect();
        self.push_accessor(&bytes, target, FLOAT, count, kind)
    }

    pub(crate) fn push_indices(&mut self, indices: &[u32], short: bool) -> usize {
        let (bytes, component): (Vec<u8>, u32) = if short {
            (
                indices
                    .iter()
                    .flat_map(|&i| (i as u16).to_le_bytes())
                    .collect(),
                UNSIGNED_SHORT,
            )
        } else {
            (
                indices.iter().flat_map(|i| i.to_le_bytes()).collect(),
                UNSIGNED_INT,
            )
        };
        self.push_accessor(
            &bytes,
            Some(ELEMENT_ARRAY_BUFFER),
            component,
            indices.len(),
            "SCALAR",
        )
    }

    pub(crate) fn set_bounds(&mut self, accessor: usize, min: [f32; 3], max: [f32; 3]) {
        self.accessors[accessor]["min"] = json!(min);
        self.accessors[accessor]["max"] = json!(max);
    }
}

/// What to write besides the model itself.
pub struct GltfOptions<'a> {
    /// The model's path (`models/heroes/pudge/pudge.vmdl_c`): the root node's name and the
    /// prefix of the mesh names.
    pub name: &'a str,
    /// Only these render meshes, when given (by their names in the model).
    pub meshes: Option<&'a [&'a str]>,
    /// Whether to write the skeleton and skin: models that animate, or wear onto one that does.
    /// Without it, the meshes stand alone and keep only their vertex bone weights.
    pub skeleton: bool,
    /// Materials by path (`materials/.../x.vmat`).
    pub materials: &'a HashMap<String, Material>,
    /// The image file a texture (`.vtex` path) is written to, relative to the `.glb`.
    pub texture_uri: &'a dyn Fn(&str) -> String,
    /// Animations of the skeleton (written only with it).
    pub clips: &'a [Clip],
    /// What the file says wrote it (glTF's `asset.generator`).
    pub generator: &'a str,
}

#[derive(Default)]
struct Builder {
    buf: GltfBuffer,
    nodes: Vec<Json>,
    meshes: Vec<Json>,
    skins: Vec<Json>,
    materials: Vec<Json>,
    /// Materials by path and tint (its bits).
    material_index: HashMap<(String, [u32; 4]), usize>,
    images: Images,
    /// Keyframe time accessors by their bits, shared by the samplers with the same times.
    time_index: HashMap<Vec<u32>, usize>,
}

/// The model as a `.glb` file, and the images its materials use (to be written next to it,
/// each under the name `options.texture_uri` gave it).
pub fn write_glb(model: &Model, options: &GltfOptions) -> Result<(Vec<u8>, Vec<ExportedTexture>)> {
    write_glb_in(model, options, &mut Budget::with_limit("glTF", MAX_GLB))
}

pub(crate) fn write_glb_in(
    model: &Model,
    options: &GltfOptions,
    budget: &mut Budget,
) -> Result<(Vec<u8>, Vec<ExportedTexture>)> {
    check(model, options, budget)?;
    let mut b = Builder::default();
    let mut scene = Vec::new();
    let mut face_meshes = Vec::new();
    if options.skeleton {
        b.skeleton(model, options.name);
        scene.push(0);
    }
    let mut rest_binds = None;
    let mut shared_skin = None;
    let write_skins = options.skeleton && !model.bones.is_empty();
    for mesh in model.meshes.iter().filter(|mesh| selected(mesh, options)) {
        let mut skin = None;
        if write_skins && is_skinned(mesh) {
            let rest = match &rest_binds {
                Some(rest) => rest,
                None => rest_binds.insert(rest_inverse_binds(model)?),
            };
            skin = Some(match mesh_inverse_binds(mesh) {
                Some(authored) => {
                    let mut matrices = rest.clone();
                    for bind in authored.iter().rev() {
                        matrices[usize::from(bind.joint)] = bind.matrix;
                    }
                    b.skin(&matrices)
                }
                None => *shared_skin.get_or_insert_with(|| b.skin(rest)),
            });
        }
        let node = b.mesh_node(mesh, options, skin)?;
        scene.push(node);
        if options.skeleton
            && !options.clips.is_empty()
            && !mesh.targets.is_empty()
            && mesh.draws().next().is_some()
            && let Some(set) = &mesh.morph
        {
            budget.slots::<morph::FaceMesh>(1)?;
            face_meshes.push(morph::FaceMesh {
                node,
                flex: &set.flex,
                targets: &mesh.targets,
            });
        }
    }
    let animations = b.animations(options, &face_meshes, budget)?;
    let mut root = json!({
        "asset": { "version": "2.0", "generator": options.generator },
    });
    if !scene.is_empty() {
        root["scene"] = json!(0);
        root["scenes"] = json!([{ "nodes": scene }]);
    }
    if !b.nodes.is_empty() {
        root["nodes"] = json!(b.nodes);
    }
    if !b.meshes.is_empty() {
        root["meshes"] = json!(b.meshes);
    }
    if !b.materials.is_empty() {
        root["materials"] = json!(b.materials);
    }
    if !b.buf.bin.is_empty() {
        root["accessors"] = json!(b.buf.accessors);
        root["bufferViews"] = json!(b.buf.views);
        root["buffers"] = json!([{ "byteLength": b.buf.bin.len() }]);
    }
    if !animations.is_empty() {
        root["animations"] = json!(animations);
    }
    if !b.skins.is_empty() {
        root["skins"] = json!(b.skins);
    }
    write_material_bindings(&mut root, &b.images.list);
    Ok((container(&root, &b.buf.bin)?, b.images.list))
}

fn selected(mesh: &Mesh, options: &GltfOptions) -> bool {
    options
        .meshes
        .is_none_or(|keep| keep.contains(&mesh.name.as_str()))
}

fn is_skinned(mesh: &Mesh) -> bool {
    let mut draws = mesh.draws().peekable();
    draws.peek().is_some() && draws.all(|p| mesh.vertices[p.vertices].skin.is_some())
}

fn mesh_inverse_binds(mesh: &Mesh) -> Option<&std::sync::Arc<[InverseBind]>> {
    let first = mesh.draws().next()?;
    mesh.vertices[first.vertices].inverse_bind_matrices.as_ref()
}

/// Write the one-to-one texture and image tables and the extensions they and materials use.
pub(crate) fn write_material_bindings(root: &mut Json, list: &[ExportedTexture]) {
    const BASISU: &str = "KHR_texture_basisu";
    let mut extensions = extensions_used(root["materials"].as_array().map_or(&[], Vec::as_slice));
    if !list.is_empty() {
        let mut uses_basisu = false;
        let textures: Vec<_> = list
            .iter()
            .enumerate()
            .map(|(index, texture)| {
                if texture.uses_basisu() {
                    uses_basisu = true;
                    json!({ "sampler": 0, "extensions": { (BASISU): { "source": index } } })
                } else {
                    json!({ "sampler": 0, "source": index })
                }
            })
            .collect();
        let images: Vec<_> = list
            .iter()
            .map(|texture| json!({ "name": texture.uri, "uri": texture.uri }))
            .collect();
        root["textures"] = Json::Array(textures);
        root["images"] = Json::Array(images);
        root["samplers"] = json!([{ "magFilter": 9729, "minFilter": 9987 }]);
        if uses_basisu {
            extensions.push(BASISU.to_owned());
            root["extensionsRequired"] = json!([BASISU]);
        }
    }
    if !extensions.is_empty() {
        root["extensionsUsed"] = json!(extensions);
    }
}

fn push_child(node: &mut Json, child: usize) {
    match node.get_mut("children").and_then(Json::as_array_mut) {
        Some(children) => children.push(json!(child)),
        None => node["children"] = json!([child]),
    }
}

/// The `.glb` container: a header, the JSON chunk (space padded) and the binary chunk.
fn container(root: &Json, bin: &[u8]) -> Result<Vec<u8>> {
    let mut text = root.to_string().into_bytes();
    let text_len = text.len().next_multiple_of(4);
    let data_len = bin.len().next_multiple_of(4);
    let bin_chunk = if bin.is_empty() { 0 } else { 8 + data_len };
    let total = (20 + text_len).saturating_add(bin_chunk);
    if total > MAX_GLB {
        return Err(bad(format!("more than {MAX_GLB} bytes")));
    }
    text.resize(text_len, b' ');
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&text);
    if !bin.is_empty() {
        out.extend_from_slice(&(data_len as u32).to_le_bytes());
        out.extend_from_slice(b"BIN\0");
        out.extend_from_slice(bin);
        out.resize(total, 0);
    }
    Ok(out)
}

impl Builder {
    /// Node 0, named after the model, holding the bones (nodes 1..) in skeleton order.
    fn skeleton(&mut self, model: &Model, name: &str) {
        self.nodes.push(json!({ "name": name }));
        for bone in &model.bones {
            self.nodes.push(json!({
                "name": bone.name,
                "translation": bone.translation,
                "rotation": bone.rotation,
                "scale": ([bone.scale; 3]),
            }));
        }
        for (i, bone) in model.bones.iter().enumerate() {
            let parent = bone.parent.map_or(0, |p| p + 1);
            push_child(&mut self.nodes[parent], i + 1);
        }
        // Attachments come after the bones, so the skin's joints stay nodes 1 to the bone count.
        for attachment in &model.attachments {
            self.nodes.push(json!({
                "name": attachment.name,
                "translation": attachment.translation,
                "rotation": attachment.rotation,
            }));
            let child = self.nodes.len() - 1;
            push_child(&mut self.nodes[attachment.bone.map_or(0, |b| b + 1)], child);
        }
    }

    /// `values` as an accessor of vertex attributes.
    fn floats<const N: usize>(&mut self, values: &[[f32; N]], kind: &str) -> usize {
        self.floats_for(values, kind, Some(ARRAY_BUFFER))
    }

    fn floats_for<const N: usize>(
        &mut self,
        values: &[[f32; N]],
        kind: &str,
        target: Option<u32>,
    ) -> usize {
        self.buf
            .push_f32_slice(values.as_flattened(), values.len(), kind, target)
    }

    /// `attribute` as an accessor of as many components as it has.
    fn attribute(&mut self, attribute: &Attribute) -> usize {
        let width = attribute.width.clamp(1, 4);
        let values: Vec<f32> = attribute
            .values
            .iter()
            .flat_map(|v| &v[..width])
            .copied()
            .collect();
        let kind = ["SCALAR", "VEC2", "VEC3", "VEC4"][width - 1];
        self.buf
            .push_f32_slice(&values, attribute.values.len(), kind, Some(ARRAY_BUFFER))
    }

    fn attributes(&mut self, v: &Vertices) -> Json {
        let position = self.floats(&v.positions, "VEC3");
        if let Some((min, max)) = bounds(&v.positions) {
            self.buf.set_bounds(position, min, max);
        }
        let mut attributes = json!({ "POSITION": position });
        if let Some(normals) = &v.normals {
            attributes["NORMAL"] = json!(self.floats(normals, "VEC3"));
        }
        if let Some(tangents) = &v.tangents {
            attributes["TANGENT"] = json!(self.floats(tangents, "VEC4"));
        }
        for (i, uv) in v.uvs.iter().enumerate() {
            attributes[format!("TEXCOORD_{i}")] = json!(self.floats(uv, "VEC2"));
        }
        for extra in &v.extra {
            attributes[&extra.name] = json!(self.attribute(extra));
        }
        for (set, skin) in [&v.skin, &v.skin_secondary].into_iter().enumerate() {
            let Some(skin) = skin else { continue };
            let bytes: Vec<u8> = skin
                .joints
                .iter()
                .flatten()
                .flat_map(|j| j.to_le_bytes())
                .collect();
            let joints_acc = self.buf.push_accessor(
                &bytes,
                Some(ARRAY_BUFFER),
                UNSIGNED_SHORT,
                skin.joints.len(),
                "VEC4",
            );
            attributes[format!("JOINTS_{set}")] = json!(joints_acc);
            attributes[format!("WEIGHTS_{set}")] = json!(self.floats(&skin.weights, "VEC4"));
        }
        attributes
    }

    /// A node with the render mesh `mesh` and optional skin.
    fn mesh_node(
        &mut self,
        mesh: &Mesh,
        options: &GltfOptions,
        skin: Option<usize>,
    ) -> Result<usize> {
        let name = format!("{}.{}", options.name, mesh.name);
        let mut draws = mesh.draws().peekable();
        if draws.peek().is_none() {
            self.nodes.push(json!({ "name": name }));
            return Ok(self.nodes.len() - 1);
        }
        let mut accessors = vec![None; mesh.vertices.len()];
        let mut vb_targets: Vec<Option<Vec<Json>>> = vec![None; mesh.vertices.len()];
        let mut offsets = Vec::with_capacity(mesh.vertices.len());
        let mut cursor = 0usize;
        for vertices in &mesh.vertices {
            offsets.push(cursor);
            cursor += vertices.len();
        }
        let single_targets = if mesh.vertices.len() == 1 {
            Some(self.targets_range(mesh, 0, 0..cursor))
        } else {
            None
        };
        let mut primitives = Vec::new();
        for p in draws {
            let attributes = accessors[p.vertices]
                .get_or_insert_with(|| self.attributes(&mesh.vertices[p.vertices]));
            let indices = self.indices(&p.indices);
            let mut primitive = json!({ "attributes": attributes, "indices": indices });
            if let Some(material) = self.material(&p.material, p.tint, options)? {
                primitive["material"] = json!(material);
            }
            if !mesh.targets.is_empty() {
                let targets = match &single_targets {
                    Some(targets) => targets,
                    None => vb_targets[p.vertices].get_or_insert_with(|| {
                        let start = offsets[p.vertices];
                        let end = start + mesh.vertices[p.vertices].len();
                        self.targets_range(mesh, p.vertices, start..end)
                    }),
                };
                primitive["targets"] = json!(targets);
            }
            primitives.push(primitive);
        }
        let mut gltf_mesh = json!({ "name": name, "primitives": primitives });
        if let (false, Some(set)) = (mesh.targets.is_empty(), &mesh.morph) {
            gltf_mesh["extras"] = face_extras(mesh, &set.flex);
        }
        if let Some((min, max)) = mesh_bounds(mesh) {
            gltf_mesh["extras"]["render_bounds"] = json!({ "min": min, "max": max });
        }
        self.meshes.push(gltf_mesh);
        let mut node = json!({ "name": name, "mesh": self.meshes.len() - 1 });
        if let Some(skin) = skin {
            node["skin"] = json!(skin);
        }
        self.nodes.push(node);
        Ok(self.nodes.len() - 1)
    }

    /// The morph targets for one vertex buffer's slice `[range]` of `mesh.targets`: per target
    /// its position deltas and, when that buffer has normals, its normal deltas.
    fn targets_range(
        &mut self,
        mesh: &Mesh,
        vb: usize,
        range: std::ops::Range<usize>,
    ) -> Vec<Json> {
        let normals = mesh.vertices.get(vb).is_some_and(|v| v.normals.is_some());
        let mut out = Vec::with_capacity(mesh.targets.len());
        for target in &mesh.targets {
            let positions = &target.positions[range.clone()];
            let position = self.floats_for(positions, "VEC3", None);
            if let Some((min, max)) = bounds(positions) {
                self.buf.set_bounds(position, min, max);
            }
            let mut attributes = json!({ "POSITION": position });
            if normals {
                attributes["NORMAL"] =
                    json!(self.floats_for(&target.normals[range.clone()], "VEC3", None));
            }
            out.push(attributes);
        }
        out
    }

    /// The clips, with the skeleton they animate.
    fn animations(
        &mut self,
        options: &GltfOptions,
        faces: &[morph::FaceMesh],
        budget: &mut Budget,
    ) -> Result<Vec<Json>> {
        if !options.skeleton {
            return Ok(Vec::new());
        }
        // Bounds rule execution across every clip and every selected mesh.
        let mut work = Budget::with_limit("glTF morph evaluations", 1 << 27);
        options
            .clips
            .iter()
            .map(|clip| self.animation(clip, faces, budget, &mut work))
            .collect()
    }

    /// A clip as a glTF animation: per bone (node `bone + 1`), its rotation, translation and
    /// scale channels.
    fn animation(
        &mut self,
        clip: &Clip,
        faces: &[morph::FaceMesh],
        budget: &mut Budget,
        work: &mut Budget,
    ) -> Result<Json> {
        let mut channels = Vec::new();
        let mut samplers = Vec::new();
        for (bone, track) in clip.tracks.iter().enumerate() {
            let paths = [
                ("rotation", self.sampler(&track.rotation, "VEC4")),
                ("translation", self.sampler(&track.translation, "VEC3")),
                ("scale", self.sampler(&track.scale, "VEC3")),
            ];
            for (path, sampler) in paths {
                channels.push(json!({
                    "sampler": samplers.len(),
                    "target": { "node": bone + 1, "path": path },
                }));
                samplers.push(sampler);
            }
        }
        if !faces.is_empty() && !clip.tracks.morphs.is_empty() {
            let lookup = morph::controller_tracks(&clip.tracks.morphs, budget, work)?;
            for face in faces {
                if let Some((times, weights)) = face.sample(&lookup, budget, work)? {
                    let input = self.times(&times);
                    let output = self
                        .buf
                        .push_f32_slice(&weights, weights.len(), "SCALAR", None);
                    channels.push(json!({ "sampler": samplers.len(), "target": { "node": face.node, "path": "weights" } }));
                    samplers.push(
                        json!({ "input": input, "output": output, "interpolation": "LINEAR" }),
                    );
                }
            }
        }
        if channels.is_empty() {
            return Err(bad(format!(
                "clip {} has no bound animation channels",
                clip.name
            )));
        }
        Ok(json!({ "name": clip.name, "channels": channels, "samplers": samplers }))
    }

    fn times(&mut self, times: &[f32]) -> usize {
        let bits: Vec<u32> = times.iter().map(|t| t.to_bits()).collect();
        match self.time_index.get(&bits) {
            Some(&i) => i,
            None => {
                let i = self.buf.push_f32_slice(times, times.len(), "SCALAR", None);
                self.buf.accessors[i]["min"] = json!([times[0]]);
                self.buf.accessors[i]["max"] = json!([times[times.len() - 1]]);
                self.time_index.insert(bits, i);
                i
            }
        }
    }

    fn sampler<const N: usize>(&mut self, keys: &Keys<N>, kind: &str) -> Json {
        let input = self.times(&keys.times);
        let output = self.floats_for(&keys.values, kind, None);
        json!({ "input": input, "output": output, "interpolation": "LINEAR" })
    }

    fn indices(&mut self, indices: &[u32]) -> usize {
        self.buf.push_indices(indices, false)
    }

    fn skin(&mut self, matrices: &[[f32; 16]]) -> usize {
        let inverse_binds = self.floats_for(matrices, "MAT4", None);
        let joints: Vec<usize> = (1..=matrices.len()).collect();
        let index = self.skins.len();
        self.skins
            .push(json!({ "joints": joints, "inverseBindMatrices": inverse_binds }));
        index
    }

    /// The material `path` drawn with the draw call's `tint`, made on first use; none when
    /// the file is missing.
    fn material(
        &mut self,
        path: &str,
        tint: Option<[f32; 4]>,
        options: &GltfOptions,
    ) -> Result<Option<usize>> {
        let tint = tint.unwrap_or([1.0; 4]);
        let key = (path.to_owned(), tint.map(f32::to_bits));
        if let Some(&i) = self.material_index.get(&key) {
            return Ok(Some(i));
        }
        let Some(material) = options.materials.get(path) else {
            return Ok(None);
        };
        let converted = convert(material, tint, &mut self.images, options.texture_uri)?;
        self.materials.push(converted.to_json(|image| image));
        self.material_index.insert(key, self.materials.len() - 1);
        Ok(Some(self.materials.len() - 1))
    }
}

/// Each bone's inverse world transform at rest, column major.
fn rest_inverse_binds(model: &Model) -> Result<Vec<[f32; 16]>> {
    let mut world: Vec<([f32; 4], [f32; 3], f32)> = Vec::with_capacity(model.bones.len());
    let mut matrices = Vec::with_capacity(model.bones.len());
    for bone in &model.bones {
        let (rotation, translation, scale) = match bone.parent.and_then(|p| world.get(p)) {
            Some(&(rotation, translation, scale)) => {
                let moved = rotate(rotation, bone.translation.map(|axis| axis * scale));
                let t = [0, 1, 2].map(|i| translation[i] + moved[i]);
                (multiply(rotation, bone.rotation), t, scale * bone.scale)
            }
            None => (bone.rotation, bone.translation, bone.scale),
        };
        world.push((rotation, translation, scale));
        let matrix = inverse_bone(rotation, translation, scale);
        if !finite(&[matrix]) {
            return Err(bad("a bone's inverse bind transform is not finite"));
        }
        matrices.push(matrix);
    }
    Ok(matrices)
}

/// A face's mesh extras: its targets' names (`targetNames`, as glTF readers name morph targets)
/// and how their weights are worked out (`flex`): the flexes (`descs`), the flex each target is
/// (`targets`), the controllers (`[name, min, max]`) and the rules (`[flex, [[op, data]...]]`).
fn face_extras(mesh: &Mesh, flex: &crate::face::Flex) -> Json {
    use crate::face::Op;
    let names: Vec<&str> = mesh
        .targets
        .iter()
        .map(|t| flex.descs.get(t.desc).map_or("", String::as_str))
        .collect();
    let rules: Vec<Json> = flex
        .rules
        .iter()
        .map(|(flex, ops)| {
            let ops: Vec<Json> = ops
                .iter()
                .map(|op| match *op {
                    Op::Const(v) => json!(["const", v]),
                    Op::Fetch1(i) => json!(["fetch1", i]),
                    Op::Fetch2(i) => json!(["fetch2", i]),
                    Op::Add => json!(["add"]),
                    Op::Sub => json!(["sub"]),
                    Op::Mul => json!(["mul"]),
                    Op::Div => json!(["div"]),
                    Op::Neg => json!(["neg"]),
                    Op::Max => json!(["max"]),
                    Op::Min => json!(["min"]),
                })
                .collect();
            json!([flex, ops])
        })
        .collect();
    let controllers: Vec<Json> = flex
        .controllers
        .iter()
        .map(|c| json!([c.name, c.min, c.max]))
        .collect();
    json!({
        "targetNames": names,
        "flex": {
            "descs": flex.descs,
            "targets": mesh.targets.iter().map(|t| t.desc).collect::<Vec<_>>(),
            "controllers": controllers,
            "rules": rules,
        },
    })
}

fn bad(detail: impl Into<String>) -> crate::Error {
    malformed("glTF", detail)
}

fn finite<const N: usize>(values: &[[f32; N]]) -> bool {
    values.iter().flatten().all(|v| v.is_finite())
}

/// Whether the model and options hold only what glTF can say, within [`MAX_GLB`].
fn check(model: &Model, options: &GltfOptions, budget: &mut Budget) -> Result<()> {
    budget.bytes(options.name.len() + JSON_ITEM)?;
    for (i, bone) in model.bones.iter().enumerate() {
        if bone.parent.is_some_and(|p| p >= i) {
            return Err(bad(format!("bone {i} has parent {:?}", bone.parent)));
        }
        if !finite(&[bone.translation])
            || !finite(&[bone.rotation])
            || !valid_bone_scale(bone.scale)
        {
            return Err(bad(format!("bone {i} is not finite")));
        }
        budget.bytes(bone.name.len() + 64 + JSON_ITEM)?;
    }
    for attachment in &model.attachments {
        if attachment.bone.is_some_and(|b| b >= model.bones.len()) {
            return Err(bad(format!(
                "attachment {} on bone {:?}",
                attachment.name, attachment.bone
            )));
        }
        if !finite(&[attachment.translation]) || !finite(&[attachment.rotation]) {
            return Err(bad(format!("attachment {} is not finite", attachment.name)));
        }
        budget.bytes(attachment.name.len() + 64 + JSON_ITEM)?;
    }
    let kept = model.meshes.iter().filter(|mesh| selected(mesh, options));
    let mut made = std::collections::HashSet::new();
    let mut shared_skin = false;
    for mesh in kept {
        budget.bytes(options.name.len())?;
        budget.bytes(mesh.name.len() + JSON_ITEM)?;
        for v in &mesh.vertices {
            budget.bytes(check_vertices(
                v,
                options.skeleton.then_some(model.bones.len()),
            )?)?;
        }
        if options.skeleton && !model.bones.is_empty() && is_skinned(mesh) {
            let authored = check_mesh_binds(mesh, model.bones.len())?;
            if authored || !shared_skin {
                budget.slots::<([f32; 16], Json, usize)>(model.bones.len())?;
                budget.bytes(3 * JSON_ITEM)?;
            }
            shared_skin |= !authored;
        }
        budget.bytes(check_targets(mesh)?)?;
        for (i, p) in mesh.primitives.iter().enumerate() {
            let count = mesh.vertices.get(p.vertices).map(Vertices::len);
            let count = count.ok_or_else(|| bad(format!("{}: draw call {i}", mesh.name)))?;
            if count == 0 || p.indices.is_empty() {
                continue;
            }
            if !p.indices.len().is_multiple_of(3) {
                return Err(bad(format!(
                    "{}: draw call {i} has incomplete triangles",
                    mesh.name
                )));
            }
            if p.indices.iter().any(|&v| v as usize >= count) {
                return Err(bad(format!(
                    "{}: an index past {count} vertices",
                    mesh.name
                )));
            }
            if !p.tint.is_none_or(|t| finite(&[t])) {
                return Err(bad(format!("{}: draw call {i}'s tint", mesh.name)));
            }
            budget.slots::<u32>(p.indices.len())?;
            budget.bytes(p.material.len() + 2 * JSON_ITEM)?;
            // A material is written once per tint it is drawn with.
            let key = (
                p.material.as_str(),
                p.tint.unwrap_or([1.0; 4]).map(f32::to_bits),
            );
            if let Some(m) = options.materials.get(&p.material)
                && made.insert(key)
            {
                budget.bytes(m.json_size())?;
            }
        }
    }
    if options.skeleton {
        for clip in options.clips {
            budget.bytes(check_clip(clip, model.bones.len())?)?;
        }
    }
    Ok(())
}

fn check_mesh_binds(mesh: &Mesh, bones: usize) -> Result<bool> {
    let binds = mesh_inverse_binds(mesh);
    if let Some(binds) = binds
        && binds.iter().any(|bind| {
            let m = bind.matrix;
            usize::from(bind.joint) >= bones
                || !finite(&[m])
                || [m[3], m[7], m[11], m[15]] != [0.0, 0.0, 0.0, 1.0]
        })
    {
        return Err(bad("an invalid inverse bind transform"));
    }
    let consistent = mesh.vertices.iter().filter(|v| v.skin.is_some()).all(|v| {
        match (binds, &v.inverse_bind_matrices) {
            (None, None) => true,
            (Some(first), Some(other)) => std::sync::Arc::ptr_eq(first, other) || first == other,
            _ => false,
        }
    });
    if !consistent {
        return Err(bad(format!(
            "{}: skinned buffers disagree on inverse binds",
            mesh.name
        )));
    }
    Ok(binds.is_some())
}

/// The bytes a mesh's morph targets take, when each covers all vertex buffers sequentially with
/// finite deltas.
fn check_targets(mesh: &Mesh) -> Result<usize> {
    let total: usize = mesh.vertices.iter().map(Vertices::len).sum();
    let buffers = mesh.vertices.len().max(1);
    let mut size = 0usize;
    for target in &mesh.targets {
        let fits = total > 0 && target.positions.len() == total && target.normals.len() == total;
        if !fits || !finite(&target.positions) || !finite(&target.normals) {
            return Err(bad(format!("{}: a morph target", mesh.name)));
        }
        size = size
            .saturating_add(total.saturating_mul(24))
            .saturating_add(buffers.saturating_mul(4 * JSON_ITEM));
    }
    if !mesh.targets.is_empty() {
        let draws = mesh.draws().count();
        // Each primitive owns a JSON reference object for every target.
        size = size.saturating_add(
            draws
                .saturating_mul(mesh.targets.len())
                .saturating_mul(JSON_ITEM),
        );
        if draws != 0
            && let Some(set) = &mesh.morph
        {
            // face_extras writes the description table and each selected name again.
            for desc in &set.flex.descs {
                size = size.saturating_add(desc.len()).saturating_add(JSON_ITEM);
            }
            for target in &mesh.targets {
                if let Some(name) = set.flex.descs.get(target.desc) {
                    size = size.saturating_add(name.len());
                }
            }
            for controller in &set.flex.controllers {
                size = size
                    .saturating_add(controller.name.len())
                    .saturating_add(JSON_ITEM);
            }
            for (_, ops) in &set.flex.rules {
                size = size.saturating_add(ops.len().saturating_add(1).saturating_mul(JSON_ITEM));
            }
        }
    }
    Ok(size)
}

/// The bytes a vertex set takes, when its attributes are all as long as its positions and
/// finite, and its joints (when the skeleton is written, of `bones` bones) are bones.
fn check_vertices(v: &Vertices, bones: Option<usize>) -> Result<usize> {
    let n = v.len();
    let same = |len: usize| len == n;
    let skins = || [&v.skin, &v.skin_secondary].into_iter().flatten();
    let lengths = v.normals.as_ref().is_none_or(|a| same(a.len()))
        && v.tangents.as_ref().is_none_or(|a| same(a.len()))
        && v.uvs.iter().all(|a| same(a.len()))
        && v.extra.iter().all(|a| same(a.values.len()))
        && skins().all(|s| same(s.joints.len()) && same(s.weights.len()));
    if !lengths {
        return Err(bad("attributes of unequal lengths"));
    }
    if v.skin.is_none() && v.skin_secondary.is_some() {
        return Err(bad("secondary joint attributes without primary attributes"));
    }
    let numbers = finite(&v.positions)
        && v.normals.as_deref().is_none_or(finite)
        && v.tangents.as_deref().is_none_or(finite)
        && v.uvs.iter().all(|a| finite(a))
        && v.extra.iter().all(|a| finite(&a.values))
        && skins().all(|s| finite(&s.weights));
    if !numbers {
        return Err(bad("an attribute that is not finite"));
    }
    let mut names = std::collections::HashSet::new();
    for a in &v.extra {
        if !(1..=4).contains(&a.width) || !extra_name(&a.name, a.width) || !names.insert(&a.name) {
            return Err(bad(format!("attribute {:?} of width {}", a.name, a.width)));
        }
    }
    if let Some(bones) = bones
        && skins()
            .flat_map(|skin| &skin.joints)
            .flatten()
            .any(|&j| usize::from(j) >= bones.max(1))
    {
        return Err(bad(format!("a joint past {bones} bones")));
    }
    let extra = v.extra.iter().fold(0usize, |count, attr| {
        count.saturating_add(attr.name.len() + JSON_ITEM)
    });
    let stride = (12usize + 12 + 16 + 24 + 24 * usize::from(v.skin_secondary.is_some()))
        .saturating_add(v.uvs.len().saturating_mul(8))
        .saturating_add(v.extra.len().saturating_mul(16));
    Ok(n.saturating_mul(stride)
        .saturating_add(extra)
        .saturating_add((4 + 4 * usize::from(v.skin_secondary.is_some())) * JSON_ITEM))
}

/// Whether an attribute glTF does not define for the writer may be called `name`: one of an
/// application's own (`_NAME`), or a vertex colour of three or four components.
fn extra_name(name: &str, width: usize) -> bool {
    // A set number glTF's readers parse: a u32 (`COLOR_99999999999` is no name).
    let color = name
        .strip_prefix("COLOR_")
        .is_some_and(|n| n.parse::<u32>().is_ok());
    (name.len() > 1 && name.starts_with('_')) || (color && width >= 3)
}

/// The bytes a clip takes, when it animates at most `bones` bones with keyframes glTF can
/// hold: at least one, as many values as times, increasing finite times.
fn check_clip(clip: &crate::anim::Clip, bones: usize) -> Result<usize> {
    if clip.tracks.len() > bones {
        return Err(bad(format!(
            "clip {} of {} bones",
            clip.name,
            clip.tracks.len()
        )));
    }
    fn keys<const N: usize>(keys: &Keys<N>) -> Option<usize> {
        let times = &keys.times;
        let ok = !times.is_empty()
            && times.len() == keys.values.len()
            && times.iter().all(|t| t.is_finite() && *t >= 0.0)
            && times.windows(2).all(|w| w[0] < w[1])
            && finite(&keys.values);
        ok.then(|| {
            times
                .len()
                .saturating_mul(4 * (N + 1))
                .saturating_add(4 * JSON_ITEM)
        })
    }
    let mut size = clip.name.len() + JSON_ITEM;
    for track in &clip.tracks {
        let sizes = [
            keys(&track.rotation),
            keys(&track.translation),
            keys(&track.scale),
        ];
        for s in sizes {
            size = size.saturating_add(
                s.ok_or_else(|| bad(format!("clip {}: its keyframes", clip.name)))?,
            );
        }
    }
    for track in &clip.tracks.morphs {
        let bytes = keys(&track.keys)
            .ok_or_else(|| bad(format!("clip {}: its morph keyframes", clip.name)))?;
        size = size.saturating_add(bytes).saturating_add(track.name.len());
    }
    Ok(size)
}

fn bounds(points: &[[f32; 3]]) -> Option<([f32; 3], [f32; 3])> {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for p in points {
        for i in 0..3 {
            min[i] = min_ordered(min[i], p[i]);
            max[i] = max_ordered(max[i], p[i]);
        }
    }
    (!points.is_empty()).then_some((min, max))
}

/// Render bounds remain available to clients that release CPU vertex buffers after upload.
fn mesh_bounds(mesh: &Mesh) -> Option<([f32; 3], [f32; 3])> {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    let mut used = vec![false; mesh.vertices.len()];
    for primitive in mesh.draws() {
        used[primitive.vertices] = true;
    }
    for (vertices, used) in mesh.vertices.iter().zip(used) {
        if !used {
            continue;
        }
        let Some((low, high)) = bounds(&vertices.positions) else {
            continue;
        };
        for axis in 0..3 {
            min[axis] = min_ordered(min[axis], low[axis]);
            max[axis] = max_ordered(max[axis], high[axis]);
        }
    }
    min.iter()
        .chain(&max)
        .all(|value| value.is_finite())
        .then_some((min, max))
}

/// The inverse of rotation `r` then translation `t`, as a column-major 4×4 matrix.
fn inverse_bone(r: [f32; 4], t: [f32; 3], scale: f32) -> [f32; 16] {
    let inverse = [-r[0], -r[1], -r[2], r[3]];
    let columns =
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|axis| rotate(inverse, axis));
    let moved = rotate(inverse, t);
    let mut m = [0.0; 16];
    for (c, column) in columns.iter().enumerate() {
        m[c * 4..c * 4 + 3].copy_from_slice(&column.map(|axis| axis / scale));
    }
    m[12..15].copy_from_slice(&moved.map(|v| -v / scale));
    m[15] = 1.0;
    m
}

#[cfg(test)]
mod tests {
    use super::bounds;

    #[test]
    fn position_bounds_order_signed_zero_extrema() {
        for points in [[[0.0; 3], [-0.0; 3]], [[-0.0; 3], [0.0; 3]]] {
            let (min, max) = bounds(&std::hint::black_box(points)).unwrap();
            assert_eq!(min.map(f32::to_bits), [(-0.0f32).to_bits(); 3]);
            assert_eq!(max.map(f32::to_bits), [0; 3]);
        }
    }
}
