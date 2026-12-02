use std::collections::HashMap;

use heatel::anim::{AnimationSet, read_clips};
use heatel::face::{Controller, MorphSet, Op, Target};
use heatel::gltf::{GltfOptions, write_glb};
use heatel::kv3::{self, Value};
use heatel::material::Material;
use heatel::{Model, Resource};

use super::text_kv3;
use crate::kv3_wire::{K, kv3_file, s};
use crate::{Outputs, projection, wire};

const MODEL_DATA: &str = r#"{
    m_modelSkeleton = {
        m_boneName = ["root", "one", "two", "three", "four", "five", "six", "seven"]
        m_nParent = [-1, 0, 0, 0, 0, 0, 0, 0]
        m_bonePosParent = [[4.0, 0, 0], [0, 1, 0], [0, 2, 0], [0, 3, 0], [0, 4, 0], [0, 5, 0], [0, 6, 0], [0, 7, 0]]
        m_boneRotParent = [[0, 0, 0, 1], [0, 0, 0, 1], [0, 0, 0, 1], [0, 0, 0, 1], [0, 0, 0, 1], [0, 0, 0, 1], [0, 0, 0, 1], [0, 0, 0, 1]]
    }
    m_remappingTableStarts = [0]
    m_remappingTable = [0, 1, 2, 3, 4, 5, 6, 7]
}"#;

const MODEL_CTRL: &str = r#"{
    embedded_meshes = [{
        m_Name = "face"
        m_nDataBlock = 2
        m_vertexBuffers = [{
            m_nElementCount = 3 m_nElementSizeInBytes = 28 m_nBlockIndex = 3
            m_inputLayoutFields = [
                { m_pSemanticName = "BLENDWEIGHT" m_Format = 11 m_nOffset = 20 m_nSlotType = "RENDER_SLOT_PER_VERTEX" },
                { m_pSemanticName = "POSITION" m_Format = 6 m_nOffset = 0 m_nSlotType = "RENDER_SLOT_PER_VERTEX" },
                { m_pSemanticName = "BLENDINDICES" m_Format = 12 m_nOffset = 12 m_nSlotType = "RENDER_SLOT_PER_VERTEX" },
            ]
        }]
        m_indexBuffers = [{ m_nElementCount = 3 m_nElementSizeInBytes = 2 m_nBlockIndex = 4 }]
    }]
    embedded_animation = { anim_data_block = 5 group_data_block = 6 seqgroup_data_block = 7 }
}"#;

pub(super) fn model() -> Outputs {
    let bytes = model_resource();
    let resource = Resource::parse(&bytes).expect("compiled model");
    let mut model = Model::read(&resource).expect("authored eight-weight mesh and bind poses");
    let vertices = &model.meshes[0].vertices[0];
    assert!(vertices.skin.is_some() && vertices.skin_secondary.is_some());
    assert_eq!(vertices.inverse_bind_matrices.as_ref().unwrap().len(), 8);
    add_face(&mut model);

    let animations = AnimationSet::read(&resource).expect("authored sequence");
    assert!(animations.sequences[0].flags.delta);
    let clips = read_clips(&resource, &["additive_smile"]).expect("baked additive clip");
    assert_eq!(clips.len(), 1);
    assert_eq!(clips[0].tracks.bones[0].translation.values.len(), 2);
    assert_eq!(clips[0].tracks.morphs[0].keys.values, [[0.25], [0.75]]);

    let materials = materials();
    let (glb, textures) = write_glb(
        &model,
        &GltfOptions {
            name: "models/pins/skinned_face.vmdl_c",
            meshes: None,
            skeleton: true,
            materials: &materials,
            texture_uri: &|path| format!("{path}.ktx2"),
            clips: &clips,
            generator: "heatel",
        },
    )
    .expect("GLB skinned mesh, morph targets and additive clip");
    let document = crate::conformance::glb_json(&glb);
    assert!(document["skins"][0]["inverseBindMatrices"].is_number());
    assert!(document["meshes"][0]["primitives"][0]["attributes"]["JOINTS_1"].is_number());
    assert_eq!(
        document["meshes"][0]["primitives"][0]["targets"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(
        document["animations"][0]["channels"]
            .as_array()
            .unwrap()
            .iter()
            .any(|channel| channel["target"]["path"] == "weights")
    );
    vec![
        ("skinned-morph-additive.glb", glb),
        (
            "skinned-morph-images.json",
            projection::bytes(projection::textures(&textures)),
        ),
    ]
}

fn model_resource() -> Vec<u8> {
    let mut vertices = Vec::new();
    for position in [[0.0, -0.0, 0.0], [16.0, 0.0, 0.0], [0.0, 16.0, 0.0]] {
        vertices.extend(wire::floats(&position));
        vertices.extend([0, 1, 2, 3, 4, 5, 6, 7, 80, 60, 48, 24, 16, 12, 10, 5]);
    }
    wire::resource(&[
        (b"DATA", text_kv3(MODEL_DATA)),
        (b"CTRL", text_kv3(MODEL_CTRL)),
        (b"MDAT", kv3_file(&mesh_data())),
        (b"MVTX", vertices),
        (
            b"MIDX",
            [0u16, 1, 2]
                .into_iter()
                .flat_map(u16::to_le_bytes)
                .collect(),
        ),
        (b"ANIM", kv3_file(&animation())),
        (b"AGRP", kv3_file(&animation_group())),
        (b"ASEQ", kv3_file(&sequence_group())),
    ])
}

fn mesh_data() -> K {
    let draw = |path| {
        K::Obj(vec![
            ("m_nPrimitiveType", s("RENDER_PRIM_TRIANGLES")),
            ("m_nStartIndex", K::Int(0)),
            ("m_nIndexCount", K::Int(3)),
            ("m_nBaseVertex", K::Int(0)),
            ("m_material", s(path)),
        ])
    };
    let bind = [0.5, 0., 0., 2., 0., 0.5, 0., 0., 0., 0., 0.5, 0.];
    let bone = K::Obj(vec![("m_invBindPose", K::Arr(bind.map(K::Float).to_vec()))]);
    K::Obj(vec![
        (
            "m_sceneObjects",
            K::Arr(vec![K::Obj(vec![(
                "m_drawCalls",
                K::Arr(vec![
                    draw("materials/pins/z.vmat"),
                    draw("materials/pins/a.vmat"),
                ]),
            )])]),
        ),
        (
            "m_skeleton",
            K::Obj(vec![
                ("m_nBoneWeightCount", K::Int(8)),
                ("m_bones", K::Arr(vec![bone; 8])),
            ]),
        ),
    ])
}

fn animation_group() -> K {
    let channel = |class, variable, name, id| {
        K::Obj(vec![
            ("m_szChannelClass", s(class)),
            ("m_szVariableName", s(variable)),
            ("m_szElementNameArray", K::Arr(vec![s(name)])),
            ("m_nElementIndexArray", K::Arr(vec![K::Int(id)])),
        ])
    };
    K::Obj(vec![(
        "m_decodeKey",
        K::Obj(vec![(
            "m_dataChannelArray",
            K::Arr(vec![
                channel("BoneChannel", "Position", "root", 7),
                channel("MorphChannel", "data", "smile", 12),
            ]),
        )]),
    )])
}

fn sequence_group() -> K {
    K::Obj(vec![
        ("m_localSequenceNameArray", K::Arr(vec![s("delta")])),
        (
            "m_localS1SeqDescArray",
            K::Arr(vec![K::Obj(vec![
                ("m_sName", s("additive_smile")),
                ("m_flags", K::Obj(vec![("m_bLegacyDelta", K::Bool(true))])),
                (
                    "m_fetch",
                    K::Obj(vec![("m_localReferenceArray", K::Arr(vec![K::Int(0)]))]),
                ),
            ])]),
        ),
    ])
}

fn animation() -> K {
    let segment = |channel: i16, element: i16, samples: &[f32]| {
        let bytes = [channel, 0, 1, 0, element]
            .into_iter()
            .flat_map(i16::to_le_bytes)
            .chain(wire::floats(samples))
            .collect();
        K::Obj(vec![
            ("m_nLocalChannel", K::Int(i64::from(channel))),
            ("m_container", K::Blob(bytes)),
        ])
    };
    let clip = K::Obj(vec![
        ("m_name", s("delta")),
        ("fps", K::Float(16.0)),
        (
            "m_pData",
            K::Obj(vec![
                ("m_nFrames", K::Int(2)),
                (
                    "m_frameblockArray",
                    K::Arr(vec![K::Obj(vec![
                        ("m_nStartFrame", K::Int(0)),
                        ("m_nEndFrame", K::Int(1)),
                        ("m_segmentIndexArray", K::Arr(vec![K::Int(0), K::Int(1)])),
                    ])]),
                ),
            ]),
        ),
    ]);
    let codec = |name| K::Obj(vec![("m_szName", s(name))]);
    K::Obj(vec![
        ("m_animArray", K::Arr(vec![clip])),
        (
            "m_decoderArray",
            K::Arr(vec![
                codec("CCompressedFullVector3"),
                codec("CCompressedFullFloat"),
            ]),
        ),
        (
            "m_segmentArray",
            K::Arr(vec![
                segment(0, 7, &[0., 1., 0., 2., 3., 4.]),
                segment(1, 12, &[0.25, 0.75]),
            ]),
        ),
    ])
}

fn add_face(model: &mut Model) {
    let layout = Value::object([("m_nWidth", Value::int(3)), ("m_nHeight", Value::int(1))]);
    let mut morph = MorphSet::read(&layout, "materials/pins/smile.vtex").unwrap();
    morph.flex.descs = vec!["smile".into(), "dimples".into()];
    morph.flex.controllers = vec![Controller {
        name: "smile".into(),
        min: 0.0,
        max: 1.0,
    }];
    morph.flex.rules = vec![
        (0, vec![Op::Fetch1(0)]),
        (1, vec![Op::Fetch2(0), Op::Const(0.5), Op::Mul]),
    ];
    let mesh = &mut model.meshes[0];
    mesh.morph = Some(morph);
    mesh.targets = vec![
        Target {
            desc: 1,
            positions: vec![[0.0, 0.125, 0.0]; 3],
            normals: vec![[0.0; 3]; 3],
        },
        Target {
            desc: 0,
            positions: vec![[0.25, 0.0, 0.0]; 3],
            normals: vec![[0.0; 3]; 3],
        },
    ];
}

fn materials() -> HashMap<String, Material> {
    ["a", "z"].into_iter().map(|name| {
        let path = format!("materials/pins/{name}.vmat");
        let data = kv3::parse_text(format!(r#"{{
            m_shaderName = "global_lit_simple.vfx"
            m_textureParams = [{{ m_name = "g_tColor" m_pValue = resource:"materials/pins/{name}.vtex" }}]
        }}"#).as_bytes()).unwrap();
        let material = Material::from_vmat(&path, &data.root).expect("textured material");
        (path, material)
    }).collect()
}
