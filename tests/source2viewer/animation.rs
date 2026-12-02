//! Embedded and standalone animation, both graph generations, morphs and choreography.
//! See upstream SequenceAnimationTest.cs, ClipAnimationTest.cs, MorphTest.cs and ChoreoTest.cs.

use super::{
    conformance::glb_json, data, model, package_member, parsed, texture::with_inline_mip_table, vrf,
};
use heatel::{
    Texture,
    anim::{AnimationSet, read_clips, read_sequences},
    face::{MorphSet, Scene},
    kv3::Value,
};

fn array<'a>(root: &'a Value, field: &str) -> &'a [Value] {
    root.get(field)
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("expected array {field}"))
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_animation_embedded_box_creature_clip_names_and_frames() {
    let fixture = "box_creature_ik_model.vmdl_c";
    let bytes = vrf(fixture);
    let animations = AnimationSet::read(&parsed(fixture, &bytes)).expect("embedded animation set");
    let metadata: Vec<_> = animations
        .clips
        .iter()
        .map(|clip| (clip.name.as_str(), clip.frames, clip.fps))
        .collect();
    assert_eq!(
        metadata,
        [
            ("ref_pose", 1, 30.0),
            ("box_creature_leggy_idle", 49, 30.0),
            ("box_creature_leggy_walk", 25, 30.0),
        ]
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_animation_box_creature_walk_glb_root_motion_matches_reference_distance() {
    let fixture = "box_creature_ik_model.vmdl_c";
    let walk = "box_creature_leggy_walk";
    let bytes = vrf(fixture);
    let geometry = model::read_model(fixture);
    let clips = read_clips(&parsed(fixture, &bytes), &[walk]).expect("walk clip");
    assert_eq!(clips.len(), 1);
    let glb = model::glb(fixture, &geometry, &clips);
    let json = glb_json(&glb);
    let nodes = json["nodes"].as_array().expect("GLB nodes");
    let root = nodes
        .iter()
        .position(|node| node["name"] == "root_motion")
        .expect("GLB root motion node");
    let animation = &json["animations"][0];
    assert_eq!(animation["name"], walk);
    let channels = animation["channels"].as_array().expect("GLB walk channels");
    let translation = channels
        .iter()
        .find(|channel| {
            channel["target"]["node"] == root && channel["target"]["path"] == "translation"
        })
        .expect("GLB root_motion translation channel");
    let sampler = translation["sampler"]
        .as_u64()
        .expect("GLB translation sampler") as usize;
    let output = animation["samplers"][sampler]["output"]
        .as_u64()
        .expect("GLB output accessor") as usize;
    let displacement = accessor_displacement(&glb, &json, output);
    assert!(
        (displacement - 47.92 * 0.0254).abs() < 0.02,
        "{fixture}: root_motion must travel 47.92 Source inches, got {displacement} metres"
    );
}

fn accessor_displacement(glb: &[u8], json: &serde_json::Value, output: usize) -> f32 {
    let accessor = &json["accessors"][output];
    assert_eq!(accessor["type"], "VEC3");
    assert_eq!(accessor["componentType"], 5126);
    let count = accessor["count"]
        .as_u64()
        .expect("translation accessor count") as usize;
    assert!(count >= 2, "translation must have at least two keyframes");
    let view = accessor["bufferView"]
        .as_u64()
        .expect("translation buffer view") as usize;
    let offset = json["bufferViews"][view]["byteOffset"]
        .as_u64()
        .unwrap_or(0) as usize
        + accessor["byteOffset"].as_u64().unwrap_or(0) as usize;
    let json_length = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let start = 28 + json_length + offset;
    let component = |k: usize, axis| {
        let at = start + k * 12 + axis * 4;
        f32::from_le_bytes(glb[at..at + 4].try_into().unwrap())
    };
    (0usize..3)
        .map(|axis| (component(0, axis) - component(count - 1, axis)).powi(2))
        .sum::<f32>()
        .sqrt()
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave2_animation_standalone_vanim_retains_frame_tables() {
    let root = data("watermelon01.vanim_c");
    let anims = array(&root, "m_animArray");
    assert_eq!(anims.len(), 1);
    assert_eq!(
        anims[0].get("m_name").and_then(Value::as_str),
        Some("@idle")
    );
    assert_eq!(anims[0].get("fps").and_then(Value::finite_f32), Some(30.0));
    assert_eq!(
        array(&root, "m_frameData")[0]
            .get("m_nFrames")
            .and_then(Value::as_u64),
        Some(1)
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave2_animation_legacy_vanim_ntro_uses_inline_numframes() {
    let package = "info_speech_anim.vpk";
    let member = "models/extras/info_speech.vanim_c";
    let bytes = package_member(package, member);
    let resource = parsed(member, &bytes);
    let root = resource
        .data()
        .expect("legacy NTRO animation DATA")
        .expect("animation NTRO");
    let anims = array(&root, "m_animArray");
    assert_eq!(anims.len(), 1);
    let clip = &anims[0];
    assert_eq!(clip.get("m_name").and_then(Value::as_str), Some("@idle"));
    assert_eq!(clip.get("fps").and_then(Value::finite_f32), Some(12.0));
    assert_eq!(clip.get("numframes").and_then(Value::as_usize), Some(31));
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave2_animation_standalone_vagrp_preserves_external_reference_and_decode_key() {
    let root = data("asset_sequences_285461c2.vagrp_c");
    assert_eq!(
        array(&root, "m_localHAnimArray"),
        [Value::string(
            "models/285461c2/bad_ancient_ambient_blast_anim.vanim"
        )]
    );
    let decode = root
        .get("m_decodeKey")
        .expect("standalone vagrp decode key");
    assert_eq!(array(decode, "m_boneArray").len(), 12);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave2_animation_external_hand_group_resolves_idle_to_fist() {
    let fixture = "hand_l_v3_anim_group.vpk";
    let member = "models/characters/avatars/hand_l_v3.vmdl_c";
    // VRF resolves hand_l_v3_3d4e9f22.vagrp_c and its sole available vanim
    // from the same package, while skipping missing unrelated animations.
    let source = heatel::DirSource::new(super::vrf_path(""));
    let package = heatel::Vpk::open(&source, fixture).expect("external hand animation package");
    let clips = &["idle_to_fist"];
    let exported = heatel::export_model(
        &source,
        &[&package],
        member,
        &heatel::export::ModelOptions {
            skeleton: true,
            anims: clips,
            ..heatel::export::ModelOptions::new(&|name| format!("{name}.png"))
        },
    )
    .unwrap_or_else(|error| {
        panic!("{fixture}::{member}: external vagrp and vanim must produce idle_to_fist: {error}")
    });
    let clip_names: Vec<_> = exported
        .clips
        .iter()
        .map(|clip| clip.name.as_str())
        .collect();
    assert_eq!(
        clip_names, clips,
        "{fixture}: external animation from a mounted VPK"
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave2_animation_standalone_vseq_imports_ghost_sequences() {
    let fixture = "ghostanim.vseq_c";
    let bytes = vrf(fixture);
    let sequences = read_sequences(&parsed(fixture, &bytes)).expect("ghost sequence library");
    assert!(
        sequences.iter().any(|sequence| sequence.name == "idle"),
        "{fixture}: standalone sequence library has an idle sequence but the typed reader returned {}",
        sequences.len()
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_animation_animgraph1_model_binding_tree_preserves_nodes() {
    let root = data("box_creature_model.vanmgrph_c");
    assert_eq!(
        root.get("_class").and_then(Value::as_str),
        Some("CAnimGraphModelBinding")
    );
    assert_eq!(
        root.get("m_modelName").and_then(Value::as_str),
        Some("models/creatures/box_creature/box_creature_model.vmdl")
    );
    let shared = root.get("m_pSharedData").expect("AnimGraph 1 shared data");
    assert_eq!(array(shared, "m_nodes").len(), 4);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_animation_animgraph2_nova_graph_tree_retains_control_parameters() {
    let root = data("viewmodel_gun.vnmgraph+nova.vnmgraph_c");
    assert_eq!(
        root.get("m_variationID").and_then(Value::as_str),
        Some("nova")
    );
    assert_eq!(root.get("m_nRootNodeIdx").and_then(Value::as_i64), Some(22));
    let ids = array(&root, "m_controlParameterIDs");
    assert_eq!(ids.len(), 16);
    assert!(ids.contains(&Value::string("weapon_ammo")));
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_animation_animgraph2_external_variation_preserves_skeleton_reference() {
    let root = data("test.vnmgraph+default.vnmvar_c");
    assert_eq!(
        root.get("m_graphDefinition").and_then(Value::as_str),
        Some("animgraphs/test.vnmgraph")
    );
    let set = root.get("m_dataSet").expect("AnimGraph 2 dataset");
    assert_eq!(
        set.get("m_variationID").and_then(Value::as_str),
        Some("Default")
    );
    assert_eq!(
        set.get("m_skeleton").and_then(Value::as_str),
        Some("models/animgraph2/trooper_humanoid/trooper_humanoid_ag2.vnmskel")
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_animation_animgraph2_nova_clip_data_preserves_event_classes_and_timing() {
    let root = data("shoot1_nova.vnmclip_c");
    let duration = root
        .get("m_flDuration")
        .and_then(Value::finite_f32)
        .expect("Nova clip duration");
    assert!((duration - 0.8).abs() < 1e-4);
    let events = array(&root, "m_events");
    let classes: Vec<_> = events
        .iter()
        .map(|event| event.get("_class").and_then(Value::as_str))
        .collect();
    assert_eq!(
        classes,
        [
            "CNmIDEvent",
            "CNmParticleEvent",
            "CNmSoundEvent",
            "CNmParticleEvent"
        ]
        .map(Some)
    );
    let seconds = |event: &Value, key| {
        event
            .get(key)
            .and_then(|time| time.get("m_flValue"))
            .and_then(Value::finite_f32)
            .expect("normalized event time")
            * duration
    };
    assert_eq!(
        events[2].get("m_name").and_then(Value::as_str),
        Some("Weapon_Nova.Pump_Q")
    );
    assert!((seconds(&events[2], "m_flStartTime") - 0.233333).abs() < 1e-4);
    assert_eq!(
        events[0].get("m_ID").and_then(Value::as_str),
        Some("WPN_BLOCK_INSPECT")
    );
    assert!((seconds(&events[0], "m_flDuration") - 0.7).abs() < 1e-4);
    assert_eq!(
        events[3].get("m_hParticleSystem").and_then(Value::as_str),
        Some("particles/weapons/cs_weapon_fx/weapon_shell_casing_shotgun_nova.vpcf")
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_animation_animgraph2_ak47_skeleton_data_retains_bone_order_and_hierarchy() {
    let root = data("ak47.vnmskel_c");
    let names: Vec<_> = array(&root, "m_boneIDs")
        .iter()
        .map(Value::as_str)
        .collect();
    assert_eq!(
        names,
        [
            "weapon",
            "weapon_offset",
            "bolt",
            "clip",
            "cliprelease",
            "econ",
            "muzzle",
            "trigger"
        ]
        .map(Some)
    );
    let parents: Vec<_> = array(&root, "m_parentIndices")
        .iter()
        .map(Value::as_i64)
        .collect();
    assert_eq!(parents, [-1, 0, 1, 1, 1, 1, 1, 1].map(Some));
    assert_eq!(
        array(&root, "m_parentSpaceReferencePose").len(),
        names.len()
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_animation_animgraph2_ik_empty_tables_are_preserved_as_arrays() {
    let root = data("ivy.vnmikrig_c");
    assert!(array(&root, "m_vecBodies").is_empty());
    assert!(array(&root, "m_vecJoints").is_empty());
    assert_eq!(root.get("m_skeleton").and_then(Value::as_str), Some(""));
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_animation_rubick_standalone_morph_atlas_has_reference_deltas() {
    let fixture = "rubick_head_morph.vpk";
    let morph_path = "models/heroes/rubick/rubick_head_model.vmorf_c";
    let atlas_path = "models/heroes/rubick/rubick_head_model_vmorf.vtex_c";
    let bytes = package_member(fixture, morph_path);
    let root = parsed(morph_path, &bytes)
        .data()
        .expect("standalone vmorf data")
        .expect("morph KV3");
    let morph = MorphSet::read(&root, atlas_path).expect("standalone morph rules");
    let controllers: Vec<_> = morph
        .flex
        .controllers
        .iter()
        .map(|c| (c.name.as_str(), c.min, c.max))
        .collect();
    assert_eq!(
        controllers,
        [
            ("rubick_head_blink_L", 0.0, 1.0),
            ("rubick_head_blink_R", 0.0, 1.0)
        ]
    );
    assert_eq!(morph.flex.rules.len(), 2);
    let bytes = with_inline_mip_table(package_member(fixture, atlas_path));
    let atlas = Texture::parse(&bytes).expect("morph atlas texture");
    let rgba = atlas.to_rgba8().expect("morph atlas RGBA stream");
    let targets = morph
        .targets(
            &rgba,
            (atlas.width() as usize, atlas.height() as usize),
            672,
        )
        .expect("standalone morph deltas");
    assert_eq!(targets.len(), 2, "two separate authored blink targets");
    for (index, target) in targets.into_iter().enumerate() {
        assert_eq!(
            target.positions.len(),
            672,
            "{morph_path}: blink target {index} vertex count"
        );
        assert_eq!(
            target
                .positions
                .iter()
                .filter(|&&delta| delta != [0.0; 3])
                .count(),
            112,
            "{morph_path}: blink target {index} nonzero position deltas from the standalone atlas"
        );
    }
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_animation_deadlock_lash_choreography_projects_flex_events() {
    let root = data("lash_test.vcd_c");
    let scene = Scene::read(&root).expect("Lash choreography");
    assert_eq!(scene.events.len(), 3);
    assert!(scene.events.iter().all(|event| event.end > event.start));
}

fn check_choreo_list(fixture: &str, scenes: usize) {
    let bytes = vrf(fixture);
    let resource = parsed(fixture, &bytes);
    let wire = resource.block(b"DATA").expect("choreography list DATA");
    assert_eq!(
        u32::from_le_bytes(wire[4..8].try_into().unwrap()) as usize,
        scenes
    );
    assert!(
        wire.windows(4).any(|word| word == b"LZMA"),
        "{fixture}: compressed scene"
    );
    let root = resource.data()
        .unwrap_or_else(|| panic!("{fixture}: BVCD/LZMA scene list needs {scenes} decoded scenes, but Resource::data returned no tree"))
        .expect("decoded choreography scene list");
    assert_eq!(array(&root, "scenes").len(), scenes);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_animation_bvcd_v8_lzma_scene_list_exposes_28_scenes() {
    check_choreo_list("dev_zoo.vcdlist_c", 28);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_animation_bvcd_v17_lzma_scene_list_exposes_single_scene() {
    check_choreo_list("test.vcdlist_c", 1);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_animation_steamvr_hand_rig_preserves_middle_finger_chain() {
    let fixture = "hand_l_v3_anim_group.vpk";
    let member = "models/characters/avatars/hand_l_v3.vmdl_c";
    let bytes = package_member(fixture, member);
    let rig = heatel::model::ModelRig::read(&parsed(member, &bytes)).expect("SteamVR hand rig");
    assert_eq!(rig.bones.len(), 20);
    assert_eq!(rig.bones[0].name, "handL_root");
    assert_eq!(rig.bones[3].name, "handL_midd_1");
}
