//! Entity encodings, world links, collision and navigation fixtures.
//! Upstream oracles include EntityLumpTest.cs, RubikonPhysicsTest.cs and NavTest.cs.

use super::{data, package_member, parsed, vrf, vrf_path};
use heatel::{
    Budget, DirSource, Vpk,
    kv3::Value,
    physics::{CornerStore, Physics},
    world::{EntityLump, GridNav, WorldDescriptors},
};

fn entities(fixture: &str) -> EntityLump {
    let bytes = vrf(fixture);
    EntityLump::read(&parsed(fixture, &bytes))
        .unwrap_or_else(|error| panic!("{fixture}: entity import: {error}"))
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave3_world_old_blackmap_binary_entities_resolve_hashed_keys() {
    let lump = entities("default_ents.vents_c");
    assert_eq!(lump.entities.len(), 23);
    let first = &lump.entities[0];
    assert_eq!(
        first.get("classname").and_then(Value::as_str),
        Some("worldspawn")
    );
    assert_eq!(
        first.get("worldname").and_then(Value::as_str),
        Some("blackmap")
    );
    assert_eq!(first.as_object().map(heatel::kv3::Object::len), Some(26));
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave3_world_legacy_kv3_data_imports_22_binary_entities() {
    let lump = entities("default_ents_kv3_v0.vents_c");
    assert_eq!(lump.entities.len(), 22);
    assert!(
        lump.entities
            .iter()
            .all(|value| value.get("classname").is_some())
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave3_world_kv3_v1_data_imports_11_binary_entities() {
    let lump = entities("default_ents_kv3_v1.vents_c");
    assert_eq!(lump.entities.len(), 11);
    assert!(
        lump.entities
            .iter()
            .all(|value| value.get("classname").is_some())
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave1_world_text_kv3_data_imports_entities_and_hex_blobs() {
    let lump = entities("default_ents_kv3_text.vents_c");
    assert!(
        !lump.entities.is_empty(),
        "text entity lump contains authored entities"
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_world_kv3_v4_entity_lump_imports_worldspawn_and_all_rows() {
    let lump = entities("default_ents_kv3_v4_zstd.vents_c");
    assert_eq!(lump.entities.len(), 2064);
    assert_eq!(
        lump.entities[0].get("classname").and_then(Value::as_str),
        Some("worldspawn")
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave1_world_compiled_graphics_lump_exposes_set_on_connection() {
    let fixture = "graphics_settings_ents.vents_c";
    let lump = entities(fixture);
    let authored = data(fixture);
    let authored_rows = authored
        .get("m_entityKeyValues")
        .and_then(Value::as_array)
        .expect("authored entity rows");
    let has_set_on = |rows: &[Value]| {
        rows.iter()
            .filter_map(|entity| entity.get("m_connections").and_then(Value::as_array))
            .flatten()
            .any(|connection| {
                connection.get("m_inputName").and_then(Value::as_str) == Some("SetOn")
            })
    };
    assert!(
        has_set_on(authored_rows),
        "{fixture}: generic DATA has a SetOn connection"
    );
    assert!(
        has_set_on(&lump.entities),
        "{fixture}: EntityLump::read dropped the SetOn Entity I/O connection"
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave3_world_legacy_dota_world_node_prefix_resolves_through_ntro() {
    let world = data("world.vwrld_c");
    let nodes = world
        .get("m_worldNodes")
        .and_then(Value::as_array)
        .expect("world nodes");
    assert_eq!(nodes.len(), 1);
    assert_eq!(
        nodes[0].get("m_worldNodePrefix").and_then(Value::as_str),
        Some(r"maps\dota\worldnodes\node000")
    );
    assert_eq!(nodes[0].get("m_nParent").and_then(Value::as_i64), Some(-1));
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave3_world_nametag_descriptors_resolve_world_node_geometry() {
    let fixture = "small_map_with_material.vpk";
    let source = DirSource::new(vrf_path(""));
    let package = Vpk::open(&source, fixture).expect("nametag map VPK");
    let world = "maps/ui/nametag/world.vwrld_c";
    let descriptors = WorldDescriptors::read(&source, &[&package], world)
        .unwrap_or_else(|error| panic!("{fixture}::{world}: world descriptors: {error}"));
    let geometry = descriptors.geometry;
    assert_eq!(geometry.nodes.len(), 1);
    assert_eq!(
        geometry.nodes[0].path,
        "maps/ui/nametag/worldnodes/node000.vwnod_c"
    );
    assert!(
        !geometry.placements.is_empty(),
        "nametag map floor placement"
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave3_world_voxel_visibility_data_matches_vxvs_table_sizes() {
    let fixture = "world_visibility.vvis_c";
    let bytes = vrf(fixture);
    let resource = parsed(fixture, &bytes);
    let root = resource
        .data()
        .expect("visibility metadata tree")
        .expect("visibility KV3");
    let count = |field| root.get(field).and_then(Value::as_usize);
    assert_eq!(count("m_nBaseClusterCount"), Some(2));
    assert_eq!(count("m_nPVSBytesPerCluster"), Some(4));
    for key in ["m_NodeBlock", "m_RegionBlock"] {
        assert_eq!(
            root.get(key)
                .and_then(|block| block.get("m_nElementCount"))
                .and_then(Value::as_usize),
            Some(1)
        );
    }
    assert_eq!(resource.block(b"VXVS").map(<[u8]>::len), Some(32));
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave3_world_legacy_visibility_clusters_keep_32_bit_offsets() {
    let fixture = "world_visibility_kv2_lz4.vvis_c";
    let bytes = vrf(fixture);
    let resource = parsed(fixture, &bytes);
    let root = resource
        .data()
        .expect("legacy visibility metadata tree")
        .expect("legacy visibility KV3");
    let clusters = root
        .get("m_clusters")
        .and_then(Value::as_array)
        .expect("legacy clusters");
    assert_eq!(clusters.len(), 2);
    assert_eq!(
        clusters[1]
            .get("m_nOffsetIntoBlock")
            .and_then(Value::as_u64),
        Some(4)
    );
    assert_eq!(resource.block(b"VXVS").map(<[u8]>::len), Some(56));
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave3_world_alyx_tonemap_and_color_cube_keep_authored_data() {
    let root = data("a1_intro_world_courtyard.vpost_c");
    let exposure = root
        .get("m_toneMapParams")
        .and_then(|tone_map| tone_map.get("m_flExposureBias"))
        .and_then(Value::finite_f32)
        .expect("authored exposure bias");
    assert!((exposure - 0.4192).abs() < 1e-5);
    assert_eq!(
        root.get("m_nColorCorrectionVolumeDim")
            .and_then(Value::as_u64),
        Some(32)
    );
    let colors = root
        .get("m_colorCorrectionVolumeData")
        .and_then(Value::as_array)
        .expect("NTRO RGBA lookup table");
    assert_eq!(colors.len(), 32 * 32 * 32);
    assert_eq!(colors[0].f32_array(), Some([0.0, 0.0, 0.0, 255.0]));
    assert_eq!(colors[1].f32_array(), Some([1.0, 0.0, 0.0, 255.0]));
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave3_world_lighting_and_environment_map_blocks_remain_inspectable() {
    let lighting = data("world_lighting.vwrlt_c");
    assert_eq!(
        lighting
            .get("m_globalIlluminationMethod")
            .and_then(Value::as_str),
        Some("GLOBAL_ILLUMINATION_BAKE")
    );
    assert_eq!(
        lighting.get("m_irradVolumes").and_then(Value::as_array),
        Some([].as_slice())
    );
    let env_maps = data("world_environmentmaps.vwenvmap_c");
    assert_eq!(
        env_maps.get("m_environmentMaps").and_then(Value::as_array),
        Some([].as_slice())
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave3_world_physics_alyx_indexed_hull_retains_vertices() {
    let fixture = "arch_apartment_ixia_01_top_cap_l_01.vmdl_c";
    let bytes = vrf(fixture);
    let physics = Physics::read(&parsed(fixture, &bytes), &mut Budget::new(16 << 20))
        .expect("Alyx indexed hull");
    assert_eq!(physics.hulls.len(), 1);
    let hull = &physics.hulls[0];
    assert_eq!(hull.stored, CornerStore::Positions);
    assert_eq!(hull.vertices.len(), 8);
    assert_eq!(hull.vertices[0], [7.6293945e-6, 0.00024414062, 160.0]);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave3_world_physics_legacy_juggernaut_hull_positions() {
    let fixture = "juggernaut.vphys_c";
    let physics = Physics::from_document_root(&data(fixture), &mut Budget::new(16 << 20))
        .expect("standalone NTRO hulls");
    assert_eq!(physics.hulls.len(), 15);
    let hull = &physics.hulls[0];
    assert_eq!(hull.vertices.len(), 8);
    assert_eq!(hull.vertices[0], [-14.162005, 15.413235, -2.2308178]);
    assert_eq!(physics.attributes[hull.attributes].group, "default");
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave3_world_physics_juggernaut_joint_records_survive_ntro() {
    let root = data("juggernaut.vphys_c");
    let joints = root
        .get("m_joints")
        .and_then(Value::as_array)
        .expect("ragdoll joints");
    assert_eq!(joints.len(), 14);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave3_world_physics_void_spirit_imports_spheres_and_capsules() {
    let fixture = "void_spirit_ar.vphys_c";
    let physics = Physics::from_document_root(&data(fixture), &mut Budget::new(16 << 20))
        .expect("standalone Void Spirit collision");
    assert_eq!(
        physics.unread, 0,
        "{fixture}: typed collision leaves authored sphere/capsule shapes unread"
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave3_world_surface_properties_surface_hash_matches_physics_default() {
    let root = data("surfaceproperties.vsurf_c");
    let surfaces = root
        .get("SurfacePropertiesList")
        .and_then(Value::as_array)
        .expect("authored surface properties");
    assert_eq!(surfaces.len(), 1);
    assert_eq!(
        surfaces[0]
            .get("surfacePropertyName")
            .and_then(Value::as_str),
        Some("default")
    );
    assert_eq!(
        surfaces[0].get("m_nameHash").and_then(Value::as_u64),
        Some(1_977_497_166)
    );
    assert!(
        surfaces[0]
            .get("physics")
            .and_then(Value::as_object)
            .is_some()
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave3_world_gridnav_retains_edge_center_and_walkability() {
    let grid = GridNav::read(&vrf("test_basic.gnv")).expect("Dota navigation grid");
    assert_eq!(grid.edge, 64.0);
    assert_eq!(grid.center, [32.0, 32.0]);
    assert_eq!((grid.width, grid.height), (64, 64));
    assert_eq!(grid.min, [-32, -32]);
    assert!(grid.walkable(-32, -32));
    assert_eq!(grid.flags(-33, -32), None);
}

fn polygon_nav_header(bytes: &[u8], fixture: &str, version: u32, subversion: u32) {
    let words = bytes[..12].as_chunks::<4>().0;
    let header = [words[0], words[1], words[2]].map(u32::from_le_bytes);
    assert_eq!(
        header,
        [0xfeed_face, version, subversion],
        "{fixture}: polygon NAV header"
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave3_world_polygon_nav_v30_envelopes_and_area_count_fields() {
    for (fixture, count) in [
        ("preview_flat.nav", 3),
        ("workshop_example_tilemesh.nav", 414),
    ] {
        let bytes = vrf(fixture);
        polygon_nav_header(&bytes, fixture, 30, 0);
        let areas = u32::from_le_bytes(bytes[16..20].try_into().expect("v30 area count"));
        assert_eq!(areas, count, "{fixture}");
    }
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave3_world_polygon_nav_v35_envelope_keeps_analyzed_flag() {
    let fixture = "lobby_mapveto.nav";
    let bytes = vrf(fixture);
    polygon_nav_header(&bytes, fixture, 35, 1);
    assert_eq!(bytes[12], 1, "{fixture}: analyzed byte");
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave3_world_vpk_retains_polygon_nav_v36_data() {
    let fixture = "point_template_test.vpk";
    let path = "maps/point_template_test.nav";
    let bytes = package_member(fixture, path);
    polygon_nav_header(&bytes, path, 36, 1);
}
