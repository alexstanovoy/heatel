//! Geometry, model defaults and GLB. Reference cases are in upstream ModelDataTest.cs,
//! ModelExtractTest.cs, MeshletTest.cs and GltfExtractTest.cs.

use super::{
    conformance::{assert_gltf_buffers, assert_gltf_mesh_primitives, glb_json},
    data, parsed, vrf,
};
use heatel::{
    Model,
    anim::Clip,
    gltf::{GltfOptions, write_glb},
    kv3::Value,
    model::ModelRig,
};
use std::collections::HashMap;

pub(super) fn read_model(fixture: &str) -> Model {
    let bytes = vrf(fixture);
    Model::read(&parsed(fixture, &bytes))
        .unwrap_or_else(|error| panic!("{fixture}: typed geometry: {error}"))
}

pub(super) fn glb(fixture: &str, model: &Model, clips: &[Clip]) -> Vec<u8> {
    write_glb(
        model,
        &GltfOptions {
            name: fixture,
            meshes: None,
            skeleton: true,
            materials: &HashMap::new(),
            texture_uri: &|_| String::new(),
            clips,
            generator: "heatel",
        },
    )
    .unwrap_or_else(|error| panic!("{fixture}: GLB export: {error}"))
    .0
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave3_model_mbuf_alyx_hand_primitive_indices() {
    let fixture = "alyx_hand_left.vmdl_c";
    let bytes = vrf(fixture);
    let resource = parsed(fixture, &bytes);
    assert!(resource.block(b"MBUF").is_some(), "{fixture}: MBUF fixture");
    let model = Model::read(&resource).expect("embedded MBUF geometry");
    assert_eq!(model.meshes.len(), 1);
    let mesh = &model.meshes[0];
    assert_eq!(mesh.name, "hands_l_player_model");
    assert_eq!(mesh.vertices[0].positions.len(), 9254);
    assert_eq!(mesh.primitives.len(), 1);
    let primitive = &mesh.primitives[0];
    assert!(!primitive.indices.is_empty());
    assert!(primitive.indices.len().is_multiple_of(3));
    assert!(
        primitive
            .indices
            .iter()
            .all(|&index| (index as usize) < mesh.vertices[primitive.vertices].len())
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave3_model_meshopt_v0_stream_yields_gem_vertices() {
    let fixture = "gem_lich.vmdl_c";
    let bytes = vrf(fixture);
    let resource = parsed(fixture, &bytes);
    assert_eq!(
        resource.block(b"MVTX").and_then(|data| data.first()),
        Some(&0xa0)
    );
    let model = Model::read(&resource).expect("meshopt v0 vertex stream");
    assert_eq!(model.meshes[0].vertices[0].len(), 90);
    assert_eq!(model.meshes[0].primitives.len(), 2);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave3_model_meshopt_v1_stream_yields_lod0_vertices() {
    let fixture = "lod_test.vmdl_c";
    let bytes = vrf(fixture);
    let resource = parsed(fixture, &bytes);
    assert_eq!(
        resource.block(b"MVTX").and_then(|data| data.first()),
        Some(&0xa1)
    );
    let model = Model::read(&resource).expect("meshopt v1 vertex stream");
    assert_eq!(model.meshes[0].name, "lod0");
    assert_eq!(model.meshes[0].vertices[0].len(), 8);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave3_model_default_sas_bodygroups_choose_third_person_without_kit() {
    let fixture = "ctm_sas.vmdl_c";
    let model = read_model(fixture);
    let json = glb_json(&glb(fixture, &model, &[]));
    let meshes = json["meshes"].as_array().expect("SAS meshes");
    let names: Vec<_> = meshes
        .iter()
        .map(|mesh| mesh["name"].as_str().expect("SAS mesh name"))
        .collect();
    // Mesh-group bit 0 hides the kit. Bit 2 selects the default third-person
    // body and gloves. The first-person arms and sleeves belong to other choices.
    assert_eq!(
        names,
        [
            "ctm_sas.vmdl_c.thirdperson_body",
            "ctm_sas.vmdl_c.thirdperson_default_gloves"
        ],
        "{fixture}: default GLB scene must apply the authored SAS view and kit group masks"
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave3_model_necro_archer_bodygroup_defaults_select_one_gear_choice() {
    let fixture = "necro_archer.vmdl_c";
    let model = read_model(fixture);
    let json = glb_json(&glb(fixture, &model, &[]));
    let meshes = json["meshes"].as_array().expect("archer meshes");
    let names: Vec<_> = meshes
        .iter()
        .map(|mesh| mesh["name"].as_str().expect("archer mesh name"))
        .collect();
    assert_eq!(
        names,
        [
            "necro_archer.vmdl_c.necro_archer_model",
            "necro_archer.vmdl_c.necro_archer_gear1"
        ],
        "{fixture}: default mask selects the base model and gear choice 0"
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave3_model_authored_lod_masks_and_switch_distances_survive_data_decode() {
    let root = data("lod_test.vmdl_c");
    let masks = root
        .get("m_refLODGroupMasks")
        .and_then(Value::as_array)
        .expect("LOD masks");
    let switches = root
        .get("m_lodGroupSwitchDistances")
        .and_then(Value::as_array)
        .expect("LOD switch distances");
    assert_eq!(
        masks.iter().map(Value::as_u64).collect::<Option<Vec<_>>>(),
        Some(vec![1, 2, 4, 8, 16])
    );
    assert_eq!(
        switches
            .iter()
            .map(Value::as_f64)
            .collect::<Option<Vec<_>>>(),
        Some(vec![0.0, 5.0, 10.0, 15.0, 20.0])
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave2_model_chen_standalone_vbib_emits_a_draw() {
    let fixture = "chen_weapon.vmesh_c";
    let bytes = vrf(fixture);
    let resource = parsed(fixture, &bytes);
    assert_eq!(resource.block(b"VBIB").map(<[u8]>::len), Some(11_892));
    let model = Model::read(&resource).unwrap_or_else(|error| {
        panic!("{fixture}: standalone VBIB mesh has a material draw and should import geometry: {error}")
    });
    assert_eq!(model.meshes[0].primitives.len(), 1);
    assert_eq!(
        model.meshes[0].primitives[0].material,
        "materials/models/heroes/chen/chen_weapon_color.vmat"
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave2_model_blackout_standalone_ntro_mesh_emits_a_draw() {
    let fixture = "blackin_bg_body_lod0.vmesh_c";
    let bytes = vrf(fixture);
    let resource = parsed(fixture, &bytes);
    assert!(resource.block(b"NTRO").is_some(), "older NTRO mesh fixture");
    let model = Model::read(&resource).unwrap_or_else(|error| {
        panic!("{fixture}: standalone NTRO mesh has one draw with inline buffers: {error}")
    });
    assert_eq!(model.meshes[0].primitives.len(), 1);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave2_model_alchemist_legacy_referenced_mesh_names() {
    let root = data("alchemist.vmdl_c");
    let references = root
        .get("m_refMeshes")
        .and_then(Value::as_array)
        .expect("external meshes");
    let names: Vec<_> = references.iter().map(Value::as_str).collect();
    assert_eq!(
        names,
        [
            Some("models/heroes/alchemist/alchemist_model.vmesh"),
            Some("models/heroes/alchemist/alchemist_lod.vmesh"),
        ]
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave3_model_chen_authored_hitbox_set_remains_in_mesh_tree() {
    let root = data("chen_weapon.vmesh_c");
    let hitboxes = root
        .get("m_hitboxsets")
        .and_then(Value::as_array)
        .expect("mesh hitbox sets");
    assert_eq!(hitboxes.len(), 1);
    assert_eq!(
        hitboxes[0].get("key").and_then(Value::as_str),
        Some("default")
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave3_model_alyx_weighted_attachment_influences_resolve_to_bones() {
    let fixture = "alyx_hand_left.vmdl_c";
    let bytes = vrf(fixture);
    let rig = ModelRig::read(&parsed(fixture, &bytes)).expect("Alyx hand skeleton and attachments");
    assert_eq!(rig.bones.len(), 34);
    assert_eq!(rig.attachments.len(), 18);
    for finger in ["index", "middle", "ring", "pinky", "thumb"] {
        let name = format!("fingertip_{finger}");
        let point = rig
            .attachments
            .iter()
            .find(|point| point.name == name)
            .expect("fingertip attachment");
        let influence = &point.influences[0];
        assert_eq!(influence.weight, 1.0, "{name}");
        assert_eq!(
            rig.bones[influence.bone.expect("fingertip bone")].name,
            influence.bone_name,
            "{name}"
        );
    }
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_model_air_node_glb_has_nonempty_mesh_and_buffer() {
    let fixture = "air_node.vmdl_c";
    let model = read_model(fixture);
    let json = glb_json(&glb(fixture, &model, &[]));
    assert_eq!(json["asset"]["version"], "2.0");
    assert_gltf_mesh_primitives(&json);
    assert_gltf_buffers(&json);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave3_model_sas_glb_uses_authored_mesh_inverse_bind() {
    let fixture = "ctm_sas.vmdl_c";
    let mesh_name = "thirdperson_default_gloves";
    let bone_name = "finger_index_2_R";
    let bytes = vrf(fixture);
    let resource = parsed(fixture, &bytes);
    let control = resource
        .kv3(b"CTRL")
        .expect("SAS CTRL")
        .expect("mesh descriptors");
    let meshes = control
        .root
        .get("embedded_meshes")
        .and_then(Value::as_array)
        .expect("embedded SAS meshes");
    let block_index = meshes
        .iter()
        .find(|descriptor| descriptor.get("m_Name").and_then(Value::as_str) == Some(mesh_name))
        .and_then(|descriptor| descriptor.get("m_nDataBlock"))
        .and_then(Value::as_u64)
        .expect("SAS gloves' authored MDAT block index") as usize;
    let block = &resource.blocks()[block_index];
    assert_eq!(&block.kind, b"MDAT");
    let mesh = heatel::kv3::decode(resource.bytes(block).expect("SAS gloves MDAT bytes"))
        .expect("SAS gloves MDAT tree");
    let bones = mesh
        .root
        .get("m_skeleton")
        .and_then(|skeleton| skeleton.get("m_bones"))
        .and_then(Value::as_array)
        .expect("authored SAS mesh skeleton");
    let bind = bones
        .iter()
        .find(|bone| bone.get("m_boneName").and_then(Value::as_str) == Some(bone_name))
        .and_then(|bone| bone.get("m_invBindPose"))
        .and_then(Value::f32_array::<12>)
        .expect("authored SAS index finger inverse bind");
    // Source inverse binds store a row-major 3x4 affine transform. glTF bakes
    // (Y, Z, X) into model vertices, so inverse bind columns follow that order.
    // Translation is in bone space and only changes units.
    let expected = [
        bind[1],
        bind[5],
        bind[9],
        0.0,
        bind[2],
        bind[6],
        bind[10],
        0.0,
        bind[0],
        bind[4],
        bind[8],
        0.0,
        bind[3] * 0.0254,
        bind[7] * 0.0254,
        bind[11] * 0.0254,
        1.0,
    ];
    let glb = glb(fixture, &read_model(fixture), &[]);
    let json = glb_json(&glb);
    let actual = glb_bind(&glb, &json, &format!("{fixture}.{mesh_name}"), bone_name);
    for (component, (actual, expected)) in actual.into_iter().zip(expected).enumerate() {
        assert!(
            (actual - expected).abs() < 3e-6,
            "{fixture}: {mesh_name}'s authored inverse bind for {bone_name} component {component} is {expected}, GLB exported {actual}"
        );
    }
}

fn glb_bind(glb: &[u8], json: &serde_json::Value, mesh: &str, bone: &str) -> [f32; 16] {
    let mesh_node = json["nodes"]
        .as_array()
        .expect("model nodes")
        .iter()
        .find(|node| node["name"] == mesh)
        .expect("authored third-person mesh node");
    let skin = mesh_node["skin"].as_u64().expect("mesh skin") as usize;
    let skin = &json["skins"][skin];
    let index = skin["joints"]
        .as_array()
        .expect("skin joints")
        .iter()
        .position(|joint| {
            let node = joint.as_u64().expect("joint node index") as usize;
            json["nodes"][node]["name"] == bone
        })
        .expect("authored bone in GLB skin");
    let accessor = skin["inverseBindMatrices"]
        .as_u64()
        .expect("inverse-bind accessor") as usize;
    let accessor = &json["accessors"][accessor];
    assert_eq!(accessor["type"], "MAT4");
    assert_eq!(accessor["componentType"], 5126);
    let view = accessor["bufferView"]
        .as_u64()
        .expect("inverse-bind buffer view") as usize;
    let offset = json["bufferViews"][view]["byteOffset"]
        .as_u64()
        .unwrap_or(0) as usize
        + accessor["byteOffset"].as_u64().unwrap_or(0) as usize;
    let json_length = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let start = json_length + 28 + offset + index * 64;
    std::array::from_fn(|component| {
        let at = start + component * 4;
        f32::from_le_bytes(glb[at..at + 4].try_into().expect("float matrix component"))
    })
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave1_model_empty_vertex_stream_still_produces_gltf_with_nonempty_primitives() {
    let fixture = "empty_vertex_buffer.vmdl_c";
    let geometry = read_model(fixture);
    let glb = glb(fixture, &geometry, &[]);
    assert_gltf_mesh_primitives(&glb_json(&glb));
}
