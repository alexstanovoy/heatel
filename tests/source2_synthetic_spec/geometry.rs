use std::collections::HashMap;

use heatel::anim::{AnimationSet, read_clips};
use heatel::export::ModelOptions;
use heatel::face::{Controller, MorphSet, Op, Target};
use heatel::gltf::{GltfOptions, write_glb};
use heatel::kv3::Value;
use heatel::material::{Material, MaterialParameter, Source2Material};
use heatel::model::{Bone, Mesh, Primitive};
use heatel::vertices::Vertices;
use heatel::{Budget, Model, Resource, SliceSource, Vpk, export_model};
use serde_json::{Value as Json, json};

use crate::conformance::{
    assert_basisu_bindings, assert_gltf_buffers, assert_gltf_mesh_primitives, glb_json,
};
use crate::fixture::{K, kv3_file, s};
use crate::wire::{floats, resource, vpk_v1, words};

const MATERIAL: &str = "materials/test/paint.vmat";
const TEXTURE: &str = "materials/test/paint.vtex";
// VFX bytecode pushes a little-endian f32 literal and returns it.
const PULSE_EXPRESSION: [u8; 6] = [7, 0, 0, 0, 63, 0]; // 0.5
const TEXTURE_EXPRESSION: [u8; 6] = [7, 0, 0, 0, 64, 0]; // 2.0

fn rig_only() -> Model {
    Model {
        bones: vec![Bone {
            name: "root".into(),
            parent: None,
            translation: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: 1.0,
        }],
        meshes: vec![],
        material_groups: vec![],
        attachments: vec![],
    }
}

fn triangle() -> Model {
    let mut model = rig_only();
    model.meshes.push(Mesh {
        name: "triangle".into(),
        vertices: vec![Vertices {
            positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            uvs: vec![vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]],
            ..Vertices::default()
        }],
        primitives: vec![Primitive {
            vertices: 0,
            indices: vec![0, 1, 2],
            material: MATERIAL.into(),
            tint: None,
        }],
        morph: None,
        targets: vec![],
    });
    model
}

fn options<'a>(
    materials: &'a HashMap<String, Material>,
    texture_uri: &'a dyn Fn(&str) -> String,
) -> GltfOptions<'a> {
    GltfOptions {
        name: "synthetic",
        meshes: None,
        skeleton: true,
        materials,
        texture_uri,
        clips: &[],
        generator: "heatel conformance",
    }
}

fn with_material(data: &Value, uri: &str) -> (Json, Vec<heatel::export::ExportedTexture>) {
    let material = Material::from_vmat(MATERIAL, data).expect("authored VMAT data");
    let materials = HashMap::from([(MATERIAL.to_owned(), material)]);
    let (bytes, textures) = write_glb(&triangle(), &options(&materials, &|_| uri.to_owned()))
        .expect("export of textured triangle");
    (glb_json(&bytes), textures)
}

fn textured_material() -> Value {
    Value::object([
        ("m_shaderName", Value::string("global_lit_simple.vfx")),
        (
            "m_textureParams",
            Value::from_array([Value::object([
                ("m_name", Value::string("g_tColor")),
                ("m_pValue", Value::string(TEXTURE)),
            ])]),
        ),
    ])
}

#[test]
fn synthetic_wave1_gltf_no_draw_mesh_does_not_emit_empty_primitives() {
    let mut model = triangle();
    model.meshes[0].primitives.clear();
    let (bytes, _) = write_glb(&model, &options(&HashMap::new(), &str::to_owned))
        .expect("a no-draw model can be exported as nodes");
    assert_gltf_mesh_primitives(&glb_json(&bytes));
}

#[test]
fn synthetic_wave1_gltf_rig_only_export_has_no_zero_length_buffer() {
    let (bytes, _) = write_glb(&rig_only(), &options(&HashMap::new(), &str::to_owned))
        .expect("a rig-only model can be exported as nodes");
    assert_gltf_buffers(&glb_json(&bytes));
}

#[test]
fn synthetic_wave1_gltf_png_texture_uses_core_source_index() {
    let (document, textures) = with_material(&textured_material(), "paint.png");
    assert_eq!(textures[0].vtex, TEXTURE);
    assert_eq!(document["textures"][0]["source"], 0);
    assert_eq!(document["images"][0]["uri"], "paint.png");
}

#[test]
fn synthetic_wave1_gltf_ktx2_texture_uses_basisu_extension_source() {
    let (document, textures) = with_material(&textured_material(), "paint.ktx2");
    assert_eq!(
        textures.len(),
        1,
        "the authored color texture must be exported"
    );
    assert_basisu_bindings(&document);
}

#[cfg(feature = "encode")]
#[test]
fn synthetic_wave1_gltf_ktx2_texture_contains_basis_universal_payload() {
    use heatel::Texture;
    use ktx2::{ColorModel, SupercompressionScheme};

    let (_, textures) = with_material(&textured_material(), "paint.ktx2");
    let source = Texture::from_rgba8(4, 4, [240, 130, 24, 255].repeat(16)).expect("RGBA image");
    let image = textures[0]
        .to_ktx2(&source)
        .expect("export of KTX2 glTF companion image");
    let reader = ktx2::Reader::new(&image).expect("well-formed KTX2");
    let header = reader.header();
    assert!(
        header.format.is_none()
            && matches!(
                (reader.color_model(), header.supercompression_scheme),
                (
                    Some(ColorModel::ETC1S),
                    Some(SupercompressionScheme::BasisLZ)
                ) | (
                    Some(ColorModel::UASTC),
                    None | Some(SupercompressionScheme::Zstandard)
                )
            ),
        "KHR_texture_basisu requires ETC1S/BasisLZ or UASTC, found format {:?}, model {:?}, scheme {:?}",
        header.format,
        reader.color_model(),
        header.supercompression_scheme,
    );
}

#[test]
fn synthetic_wave1_material_color_tint_preserves_alpha_in_gltf() {
    let data = Value::object([
        ("m_shaderName", Value::string("global_lit_simple.vfx")),
        (
            "m_vectorParams",
            Value::from_array([Value::object([
                ("m_name", Value::string("g_vColorTint")),
                ("m_value", Value::from_array([1.0, 0.5, 0.25, 0.375])),
            ])]),
        ),
        (
            "m_intParams",
            Value::from_array([Value::object([
                ("m_name", Value::string("F_TRANSLUCENT")),
                ("m_nValue", Value::int(1)),
            ])]),
        ),
    ]);
    let (document, _) = with_material(&data, "paint.png");
    assert_eq!(
        document["materials"][0]["pbrMetallicRoughness"]["baseColorFactor"][3], 0.375,
        "g_vColorTint alpha must reach the exported translucent material"
    );
}

fn dynamic_material() -> Vec<u8> {
    let expression = |name, bytes: &[u8]| {
        K::Arr(vec![K::Obj(vec![
            ("m_name", s(name)),
            ("m_value", K::Blob(bytes.to_vec())),
        ])])
    };
    resource(&[(
        b"DATA",
        kv3_file(&K::Obj(vec![
            ("m_shaderName", s("global_lit_simple.vfx")),
            (
                "m_dynamicParams",
                expression("g_flPulse", &PULSE_EXPRESSION),
            ),
            (
                "m_dynamicTextureParams",
                expression("g_tCycle", &TEXTURE_EXPRESSION),
            ),
        ])),
    )])
}

#[test]
fn synthetic_wave1_material_native_dynamic_tables_keep_expression_bytes() {
    let bytes = dynamic_material();
    let resource = Resource::parse(&bytes).expect("compiled material");
    let material = Source2Material::read(&resource, &mut Budget::default())
        .expect("native material with dynamic expressions");
    assert_eq!(
        material.parameters().collect::<Vec<_>>(),
        [
            ("g_flPulse", MaterialParameter::Dynamic(&PULSE_EXPRESSION)),
            (
                "g_tCycle",
                MaterialParameter::DynamicTexture(&TEXTURE_EXPRESSION)
            ),
        ]
    );
}

#[test]
fn synthetic_wave1_material_gltf_extras_preserve_dynamic_parameters() {
    let bytes = dynamic_material();
    let data = Resource::parse(&bytes).unwrap().data().unwrap().unwrap();
    let (document, _) = with_material(&data, "paint.png");
    assert_eq!(
        document["materials"][0]["extras"]["vmat"]["DynamicParams"]["g_flPulse"],
        json!(PULSE_EXPRESSION),
        "material interchange must keep the authored dynamic parameter expression"
    );
}

#[test]
fn synthetic_wave1_material_gltf_extras_preserve_dynamic_texture_parameters() {
    let bytes = dynamic_material();
    let data = Resource::parse(&bytes).unwrap().data().unwrap().unwrap();
    let (document, _) = with_material(&data, "paint.png");
    assert_eq!(
        document["materials"][0]["extras"]["vmat"]["DynamicTextureParams"]["g_tCycle"],
        json!(TEXTURE_EXPRESSION),
        "material interchange must keep the authored dynamic texture expression"
    );
}

#[test]
fn synthetic_wave1_model_accepts_300_authored_flex_descriptions() {
    let names: Vec<_> = (0..300).map(|index| format!("flex_{index}")).collect();
    let data = Value::object([
        ("m_nWidth", Value::int(1)),
        ("m_nHeight", Value::int(1)),
        (
            "m_morphDatas",
            Value::from_array(names.iter().map(|_| {
                Value::object([("m_morphRectDatas", Value::from_array(Vec::<Value>::new()))])
            })),
        ),
        (
            "m_FlexDesc",
            Value::from_array(
                names
                    .iter()
                    .map(|name| Value::object([("m_szFacs", Value::string(name))])),
            ),
        ),
    ]);
    let morph = MorphSet::read(&data, "models/test/face_vmorf.vtex")
        .expect("a valid compiled morph set with 300 flexes must import");
    assert_eq!(morph.flex.descs, names);
}

fn layout_field(semantic: &str, format: i64, offset: i64) -> K {
    K::Obj(vec![
        ("m_pSemanticName", s(semantic)),
        ("m_Format", K::Int(format)),
        ("m_nOffset", K::Int(offset)),
        ("m_nSlotType", s("RENDER_SLOT_PER_VERTEX")),
    ])
}

fn buffer(count: i64, size: i64, block: i64, layout: Vec<K>) -> K {
    K::Obj(vec![
        ("m_nElementCount", K::Int(count)),
        ("m_nElementSizeInBytes", K::Int(size)),
        ("m_nBlockIndex", K::Int(block)),
        ("m_inputLayoutFields", K::Arr(layout)),
    ])
}

fn embedded_mesh(name: &str, vertex_buffer: K) -> K {
    K::Obj(vec![
        ("m_Name", s(name)),
        ("m_nDataBlock", K::Int(2)),
        ("m_vertexBuffers", K::Arr(vec![vertex_buffer])),
        ("m_indexBuffers", K::Arr(vec![buffer(3, 2, 4, vec![])])),
    ])
}

fn mesh_data(skeleton: K) -> K {
    let draw_call = K::Obj(vec![
        ("m_nPrimitiveType", s("RENDER_PRIM_TRIANGLES")),
        ("m_nStartIndex", K::Int(0)),
        ("m_nIndexCount", K::Int(3)),
        ("m_nBaseVertex", K::Int(0)),
        ("m_material", s(MATERIAL)),
    ]);
    K::Obj(vec![
        (
            "m_sceneObjects",
            K::Arr(vec![K::Obj(vec![("m_drawCalls", K::Arr(vec![draw_call]))])]),
        ),
        ("m_skeleton", skeleton),
    ])
}

fn compiled_model(data: K, meshes: Vec<K>, render_data: K, vertices: Vec<u8>) -> Vec<u8> {
    resource(&[
        (b"DATA", kv3_file(&data)),
        (
            b"CTRL",
            kv3_file(&K::Obj(vec![("embedded_meshes", K::Arr(meshes))])),
        ),
        (b"MDAT", kv3_file(&render_data)),
        (b"MVTX", vertices),
        (
            b"MIDX",
            [0u16, 1, 2]
                .into_iter()
                .flat_map(u16::to_le_bytes)
                .collect(),
        ),
    ])
}

fn triangle_positions() -> Vec<u8> {
    floats(&[0.0, 0.0, 0.0, 16.0, 0.0, 0.0, 0.0, 16.0, 0.0])
}

fn triangle_vbib() -> Vec<u8> {
    let mut vbib = words(&[
        16, 1, 32, 1, // vertex and index table offsets/counts
        3, 12, 40, 1, 88, 36, // vertex descriptor with one attribute
        3, 2, 0, 0, 100, 6, // index descriptor
    ]);
    vbib.extend_from_slice(b"POSITION");
    vbib.resize(96, 0);
    vbib.extend(words(&[0, 6, 0, 0, 0, 0]));
    vbib.extend(triangle_positions());
    vbib.extend([0u16, 1, 2].into_iter().flat_map(u16::to_le_bytes));
    vbib
}

#[test]
fn synthetic_wave2_model_export_resolves_standalone_referenced_mesh_geometry() {
    const MODEL_PATH: &str = "models/test/a.vmdl_c";
    const MESH_PATH: &str = "models/test/a.vmesh_c";
    let model = resource(&[(
        b"DATA",
        kv3_file(&K::Obj(vec![
            ("m_refMeshes", K::Arr(vec![s("models/test/a.vmesh")])),
            ("m_refLODGroupMasks", K::Arr(vec![K::UInt(1)])),
        ])),
    )]);
    let mesh = resource(&[
        (b"DATA", kv3_file(&mesh_data(K::Obj(vec![])))),
        (b"VBIB", triangle_vbib()),
    ]);
    let material = resource(&[(
        b"DATA",
        kv3_file(&K::Obj(vec![("m_shaderName", s("global_lit_simple.vfx"))])),
    )]);
    let (package, _) = vpk_v1(&[
        (MODEL_PATH, model),
        (MESH_PATH, mesh),
        ("materials/test/paint.vmat_c", material),
    ]);
    let mut source = SliceSource::default();
    source.insert("synthetic.vpk", package);
    let vpk = Vpk::open(&source, "synthetic.vpk").expect("generated model, mesh and material VPK");
    let export = export_model(
        &source,
        &[&vpk],
        MODEL_PATH,
        &ModelOptions::new(&str::to_owned),
    )
    .expect("model export must resolve its external m_refMeshes geometry through the mounts");
    let document = glb_json(&export.glb);
    assert_eq!(
        document["meshes"][0]["primitives"].as_array().map(Vec::len),
        Some(1)
    );
}

#[test]
fn synthetic_wave1_model_default_import_budget_accepts_large_valid_meshes() {
    const VERTICES: i64 = 400_000;
    let descriptor = buffer(VERTICES, 12, 3, vec![layout_field("POSITION", 6, 0)]);
    let meshes = (0..8)
        .map(|index| embedded_mesh(&format!("triangle_{index}"), descriptor.clone()))
        .collect();
    let mut vertices = triangle_positions();
    vertices.resize(VERTICES as usize * 12, 0);
    let bytes = compiled_model(K::Obj(vec![]), meshes, mesh_data(K::Obj(vec![])), vertices);
    let resource = Resource::parse(&bytes).expect("compiled large model");
    let reference = Model::read_in(&resource, &mut Budget::new(192 << 20))
        .expect("the generated meshes are valid within their known decoded size");
    assert_eq!(reference.meshes.len(), 8);
    drop(reference);

    let model =
        Model::read(&resource).expect("the default model budget must accept this valid model");
    assert_eq!(model.meshes.len(), 8);
}

#[test]
fn synthetic_wave3_model_default_body_group_controls_exported_draws() {
    let data = K::Obj(vec![
        (
            "m_meshGroups",
            K::Arr(vec![s("kit_@0_#&light"), s("kit_@1_#&heavy")]),
        ),
        (
            "m_refMeshGroupMasks",
            K::Arr(vec![K::UInt(1), K::UInt(2), K::UInt(2)]),
        ),
        ("m_nDefaultMeshGroupMask", K::UInt(1)),
        (
            "m_refLODGroupMasks",
            K::Arr(vec![K::UInt(1), K::UInt(1), K::UInt(2)]),
        ),
    ]);
    let descriptor = buffer(3, 12, 3, vec![layout_field("POSITION", 6, 0)]);
    let meshes = vec![
        embedded_mesh("light", descriptor.clone()),
        embedded_mesh("heavy", descriptor.clone()),
        embedded_mesh("heavy_low_detail", descriptor),
    ];
    let bytes = compiled_model(
        data,
        meshes,
        mesh_data(K::Obj(vec![])),
        triangle_positions(),
    );
    let resource = Resource::parse(&bytes).expect("compiled model with body groups");
    let all = Model::read_all_bodygroups(&resource).expect("embedded geometry in all bodygroups");
    let all_names: Vec<_> = all.meshes.iter().map(|mesh| mesh.name.as_str()).collect();
    assert_eq!(all_names, ["light", "heavy"]);

    let model = Model::read(&resource).expect("compiled embedded geometry");
    let (bytes, _) = write_glb(&model, &options(&HashMap::new(), &str::to_owned))
        .expect("model export selecting the authored defaults");
    let document = glb_json(&bytes);
    let meshes = document["meshes"].as_array().expect("drawn body group");
    let names: Vec<_> = meshes
        .iter()
        .filter_map(|mesh| mesh["name"].as_str())
        .collect();
    assert_eq!(
        names,
        ["synthetic.light"],
        "the active default mask selects the light body-group variant"
    );
}

fn skinned_model(weight_count: i64) -> Vec<u8> {
    let bones: Vec<_> = (0..weight_count)
        .map(|index| s(&format!("bone_{index}")))
        .collect();
    let zero = K::Arr(vec![K::Float(0.0); 3]);
    let identity = K::Arr(vec![
        K::Float(0.0),
        K::Float(0.0),
        K::Float(0.0),
        K::Float(1.0),
    ]);
    let data = K::Obj(vec![
        (
            "m_modelSkeleton",
            K::Obj(vec![
                ("m_boneName", K::Arr(bones)),
                ("m_nParent", K::Arr(vec![K::Int(-1); weight_count as usize])),
                ("m_bonePosParent", K::Arr(vec![zero; weight_count as usize])),
                (
                    "m_boneRotParent",
                    K::Arr(vec![identity; weight_count as usize]),
                ),
            ]),
        ),
        ("m_remappingTableStarts", K::Arr(vec![K::Int(0)])),
        (
            "m_remappingTable",
            K::Arr((0..weight_count).map(K::Int).collect()),
        ),
    ]);
    let matrix = [0.5, 0.0, 0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.5, 0.0];
    let mesh_bone = K::Obj(vec![(
        "m_invBindPose",
        K::Arr(matrix.map(K::Float).to_vec()),
    )]);
    let mesh_skeleton = K::Obj(vec![
        ("m_nBoneWeightCount", K::Int(weight_count)),
        ("m_bones", K::Arr(vec![mesh_bone; weight_count as usize])),
    ]);
    let wide = weight_count == 8;
    let layout = vec![
        layout_field("POSITION", 6, 0),
        layout_field("BLENDINDICES", if wide { 12 } else { 30 }, 12),
        layout_field("BLENDWEIGHT", if wide { 11 } else { 28 }, 12 + weight_count),
    ];
    let stride = 12 + 2 * weight_count;
    let vertices = triangle_positions()
        .as_chunks::<12>()
        .0
        .iter()
        .flat_map(|position| {
            position
                .iter()
                .copied()
                .chain(0..weight_count as u8)
                .chain((0..weight_count).map(|_| 255 / weight_count as u8))
        })
        .collect();
    compiled_model(
        data,
        vec![embedded_mesh("skinned", buffer(3, stride, 3, layout))],
        mesh_data(mesh_skeleton),
        vertices,
    )
}

#[test]
fn synthetic_wave3_model_eight_weights_export_two_gltf_influence_sets() {
    let bytes = skinned_model(8);
    let resource = Resource::parse(&bytes).expect("compiled eight-influence mesh");
    let model = Model::read(&resource)
        .expect("Source 2 packs eight byte joints and weights into the R16G16B16A16 formats");
    let (bytes, _) = write_glb(&model, &options(&HashMap::new(), &str::to_owned))
        .expect("eight authored influences can be represented without truncation in glTF");
    let document = glb_json(&bytes);
    let attributes = &document["meshes"][0]["primitives"][0]["attributes"];
    assert!(
        ["JOINTS_0", "WEIGHTS_0", "JOINTS_1", "WEIGHTS_1"]
            .iter()
            .all(|key| attributes[*key].is_u64()),
        "eight influences need two glTF joint/weight accessor pairs, found {attributes}"
    );
}

#[test]
fn synthetic_wave3_model_exports_authored_mesh_inverse_bind_matrix() {
    let bytes = skinned_model(4);
    let resource = Resource::parse(&bytes).expect("compiled model with an authored inverse bind");
    let model = Model::read(&resource).expect("skinned model");
    let (bytes, _) =
        write_glb(&model, &options(&HashMap::new(), &str::to_owned)).expect("skinned model export");
    let document = glb_json(&bytes);
    let accessor = document["skins"][0]["inverseBindMatrices"]
        .as_u64()
        .expect("inverse bind accessor") as usize;
    let matrices = accessor_floats(&bytes, &document, accessor, 16);
    let first_axis_squared: f32 = matrices[..3].iter().map(|value| value.powi(2)).sum();
    assert!(
        (first_axis_squared - 0.25).abs() <= 1e-6,
        "authored inverse bind has uniform scale 0.5, squared axis length was {first_axis_squared}"
    );
}

fn accessor_floats(glb: &[u8], document: &Json, index: usize, components: usize) -> Vec<f32> {
    let accessor = &document["accessors"][index];
    assert_eq!(accessor["componentType"], 5126, "glTF float accessor");
    let count = accessor["count"].as_u64().expect("accessor element count") as usize;
    let view = accessor["bufferView"].as_u64().expect("accessor view") as usize;
    let view = &document["bufferViews"][view];
    let component_bytes = components * size_of::<f32>();
    let stride = view["byteStride"]
        .as_u64()
        .map_or(component_bytes, |size| size as usize);
    let json_length = u32::from_le_bytes(glb[12..16].try_into().expect("GLB JSON length")) as usize;
    let bin_header = 20 + json_length;
    assert_eq!(&glb[bin_header + 4..bin_header + 8], b"BIN\0");
    let start = bin_header
        + 8
        + view["byteOffset"].as_u64().unwrap_or_default() as usize
        + accessor["byteOffset"].as_u64().unwrap_or_default() as usize;
    (0..count)
        .flat_map(|element| {
            let offset = start + element * stride;
            glb[offset..offset + component_bytes]
                .as_chunks::<4>()
                .0
                .iter()
                .copied()
                .map(f32::from_le_bytes)
        })
        .collect()
}

fn morph_clip() -> Vec<u8> {
    let ctrl = K::Obj(vec![(
        "embedded_animation",
        K::Obj(vec![
            ("anim_data_block", K::Int(2)),
            ("group_data_block", K::Int(3)),
        ]),
    )]);
    let skeleton = K::Obj(vec![(
        "m_modelSkeleton",
        K::Obj(vec![
            ("m_boneName", K::Arr(vec![s("root")])),
            ("m_nParent", K::Arr(vec![K::Int(-1)])),
            (
                "m_bonePosParent",
                K::Arr(vec![K::Arr(vec![K::Float(0.0); 3])]),
            ),
            (
                "m_boneRotParent",
                K::Arr(vec![K::Arr([0.0, 0.0, 0.0, 1.0].map(K::Float).to_vec())]),
            ),
        ]),
    )]);
    let group = K::Obj(vec![(
        "m_decodeKey",
        K::Obj(vec![(
            "m_dataChannelArray",
            K::Arr(vec![K::Obj(vec![
                ("m_szChannelClass", s("MorphChannel")),
                ("m_szVariableName", s("data")),
                ("m_szElementNameArray", K::Arr(vec![s("smile")])),
                ("m_nElementIndexArray", K::Arr(vec![K::Int(0)])),
            ])]),
        )]),
    )]);
    let clip_data = K::Obj(vec![
        ("m_nFrames", K::Int(2)),
        (
            "m_frameblockArray",
            K::Arr(vec![K::Obj(vec![
                ("m_nStartFrame", K::Int(0)),
                ("m_nEndFrame", K::Int(1)),
                ("m_segmentIndexArray", K::Arr(vec![K::Int(0)])),
            ])]),
        ),
    ]);
    let movement = K::Obj(vec![
        ("endframe", K::Int(1)),
        ("angle", K::Float(0.0)),
        ("position", K::Arr([4.0, 0.0, 0.0].map(K::Float).to_vec())),
    ]);
    let clip = K::Obj(vec![
        ("m_name", s("smile_step")),
        ("fps", K::Float(20.0)),
        ("m_pData", clip_data),
        ("m_movementArray", K::Arr(vec![movement])),
    ]);
    let segment = [0i16, 0, 1, 0, 0]
        .into_iter()
        .flat_map(i16::to_le_bytes)
        .chain(floats(&[0.25, 0.75]))
        .collect();
    let animation = K::Obj(vec![
        ("m_animArray", K::Arr(vec![clip])),
        (
            "m_decoderArray",
            K::Arr(vec![K::Obj(vec![("m_szName", s("CCompressedFullFloat"))])]),
        ),
        (
            "m_segmentArray",
            K::Arr(vec![K::Obj(vec![
                ("m_nLocalChannel", K::Int(0)),
                ("m_container", K::Blob(segment)),
            ])]),
        ),
    ]);
    resource(&[
        (b"CTRL", kv3_file(&ctrl)),
        (b"DATA", kv3_file(&skeleton)),
        (b"ANIM", kv3_file(&animation)),
        (b"AGRP", kv3_file(&group)),
    ])
}

fn smiling_triangle() -> Model {
    let mut model = triangle();
    let mut morph = MorphSet::read(
        &Value::object([("m_nWidth", Value::int(3)), ("m_nHeight", Value::int(1))]),
        "models/test/smile_vmorf.vtex",
    )
    .expect("morph target layout");
    morph.flex.descs.push("smile".into());
    morph.flex.controllers.push(Controller {
        name: "smile".into(),
        min: 0.0,
        max: 1.0,
    });
    morph.flex.rules.push((0, vec![Op::Fetch1(0)]));
    model.meshes[0].morph = Some(morph);
    model.meshes[0].targets.push(Target {
        desc: 0,
        positions: vec![[0.0, 0.2, 0.0]; 3],
        normals: vec![[0.0; 3]; 3],
    });
    model
}

fn export_morph_clip() -> (Vec<u8>, Json) {
    let bytes = morph_clip();
    let resource = Resource::parse(&bytes).expect("compiled morph animation");
    let clips = read_clips(&resource, &["smile_step"]).expect("interchange animation projection");
    assert_eq!(clips.len(), 1);
    let materials = HashMap::new();
    let mut options = options(&materials, &str::to_owned);
    options.clips = &clips;
    let (glb, _) = write_glb(&smiling_triangle(), &options).expect("animation and morph export");
    let document = glb_json(&glb);
    (glb, document)
}

#[test]
fn synthetic_wave4_animation_native_clip_keeps_authored_morph_samples() {
    let bytes = morph_clip();
    let resource = Resource::parse(&bytes).expect("compiled morph animation");
    let set = AnimationSet::read(&resource).expect("native animation set");
    let clip = set.decode_clip(0).expect("native animation clip");
    assert_eq!(clip.morphs[0].name, "smile");
    assert_eq!(clip.morphs[0].keys.values, [[0.25], [0.75]]);
}

fn animation_accessor(document: &Json, path: &str) -> Option<usize> {
    let animation = &document["animations"][0];
    let channel = animation["channels"]
        .as_array()?
        .iter()
        .find(|channel| channel["target"]["path"] == path)?;
    let sampler = channel["sampler"].as_u64()? as usize;
    animation["samplers"][sampler]["output"]
        .as_u64()
        .map(|index| index as usize)
}

#[test]
fn synthetic_wave4_animation_morph_weights_reach_gltf_animation_channel() {
    let (bytes, document) = export_morph_clip();
    assert!(document["meshes"][0]["primitives"][0]["targets"][0]["POSITION"].is_u64());
    let accessor = animation_accessor(&document, "weights")
        .expect("authored smile morph animation needs a glTF weights channel");
    assert_eq!(
        accessor_floats(&bytes, &document, accessor, 1),
        [0.25, 0.75]
    );
}

#[test]
fn synthetic_wave4_animation_root_motion_reaches_gltf_root_translation() {
    let (bytes, document) = export_morph_clip();
    let accessor = animation_accessor(&document, "translation").expect("root translation channel");
    let values = accessor_floats(&bytes, &document, accessor, 3);
    assert_eq!(values[..3], [0.0; 3]);
    let expected = 4.0 * 0.0254;
    let end = &values[values.len() - 3..];
    assert!(
        end[0].abs() <= 1e-6 && end[1].abs() <= 1e-6 && (end[2] - expected).abs() <= 1e-6,
        "4 Source units forward must reach the glTF root as {expected} m along +Z, got {end:?}"
    );
}
