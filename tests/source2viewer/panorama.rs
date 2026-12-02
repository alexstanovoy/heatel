//! Panorama compiled markup, stored scripts and styles, VData and resource manifests.

use super::{data, parsed, vrf};
use heatel::{
    kv3::Value,
    panorama::{parse_css, read_layout, read_style},
};

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_panorama_laco_layout_resolves_style_paths_and_panel() {
    let fixture = "ability_details.vxml_c";
    let layout = read_layout(&vrf(fixture)).expect("compiled Dota ability layout");
    let styles: Vec<_> = layout
        .styles
        .iter()
        .map(|style| style.path.as_str())
        .collect();
    assert_eq!(
        styles,
        [
            "panorama/styles/dotastyles.vcss_c",
            "panorama/styles/ability_details.vcss_c",
        ]
    );
    let panel = layout.root.expect("authored root panel");
    assert_eq!(panel.kind, "DOTAAbilityDetails");
    assert_eq!(panel.children[0].id.as_deref(), Some("Header"));
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_panorama_legacy_xml_layout_reads_stored_markup_without_laco() {
    let fixture = "dashboard_page_credits.vxml_c";
    let bytes = vrf(fixture);
    let layout = read_layout(&bytes).unwrap_or_else(|error| {
        panic!("{fixture}: legacy XML DATA defines real styles and panels: {error}")
    });
    assert_eq!(layout.styles[0].path, "panorama/styles/dotastyles.vcss_c");
    assert!(layout.root.is_some(), "{fixture}: legacy XML root panel");
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_panorama_v2_images_have_no_crc_and_styles_start_at_correct_offset() {
    let fixture = "thelab_debugger_v2.vcss_c";
    let bytes = vrf(fixture);
    let sheet = read_style(&bytes)
        .unwrap_or_else(|error| panic!("{fixture}: v2 CSS image entries omit CRC: {error}"));
    assert_eq!(sheet.images.len(), 2);
    assert_eq!(sheet.images[0].path, "panorama/images/collapse_tga.vtex");
    assert_eq!(sheet.images[1].path, "panorama/images/expand_tga.vtex");
    assert_eq!((sheet.images[0].width, sheet.images[0].height), (9, 9));
    let resource = parsed(fixture, &bytes);
    assert_eq!(resource.version(), 2);
    let stored = resource.block(b"DATA").expect("legacy CSS");
    let offset = 6 + sheet
        .images
        .iter()
        .map(|image| image.path.len() + 1 + 4)
        .sum::<usize>();
    let css = std::str::from_utf8(&stored[offset..]).expect("v2 CSS after two CRC-free images");
    let authored = parse_css(css).expect("complete CSS text");
    assert_eq!(
        sheet.defines, authored.defines,
        "{fixture}: defines lost to a wrong CSS image offset"
    );
    assert_eq!(
        sheet.rules, authored.rules,
        "{fixture}: rules lost to a wrong CSS image offset"
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_panorama_v3_styles_keep_image_table_and_rules() {
    let fixture = "achievement.vcss_c";
    let sheet = read_style(&vrf(fixture)).expect("compiled achievement CSS");
    assert_eq!(sheet.images.len(), 3);
    assert_eq!(sheet.rules.len(), 64);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_panorama_srma_source_map_rows_survive_generic_decode() {
    let fixture = "achievement.vcss_c";
    let bytes = vrf(fixture);
    let resource = parsed(fixture, &bytes);
    let map = resource
        .kv3(b"SrMa")
        .expect("CSS source map")
        .expect("SrMa KV3")
        .root;
    let mappings = map
        .get("DBITSLC")
        .and_then(Value::as_array)
        .expect("source line mappings");
    assert_eq!(mappings.len(), 1911);
    assert_eq!(mappings[0].f32_array(), Some([0.0, 2.0, 1.0]));
}

fn payload_without_images(fixture: &str) -> Vec<u8> {
    let bytes = vrf(fixture);
    let resource = parsed(fixture, &bytes);
    let data = resource.block(b"DATA").expect("stored Panorama DATA");
    let crc = u32::from_le_bytes(data[..4].try_into().expect("Panorama source CRC"));
    assert_eq!(data[4..6], [0, 0], "{fixture}: empty image table");
    let source = &data[6..];
    assert_eq!(crc32fast::hash(source), crc, "{fixture}: stored source CRC");
    source.to_vec()
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_panorama_javascript_data_matches_upstream_text() {
    let fixture = "multiteam_flyout_scoreboard.vjs_c";
    let actual = payload_without_images(fixture);
    let expected = vrf("ValidOutput/multiteam_flyout_scoreboard.vjs_c/DATA.txt");
    let expected = expected.strip_suffix(b"\n").unwrap_or(&expected);
    let actual = actual.strip_suffix(b"\n").unwrap_or(&actual);
    assert_eq!(actual, expected, "{fixture}: exact stored script text");
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_panorama_typescript_v2_stored_javascript_precedes_source_map() {
    let fixture = "dashboard_page_comic_book_library.vts_c";
    let bytes = vrf(fixture);
    let resource = parsed(fixture, &bytes);
    assert_eq!(resource.version(), 2);
    let data = resource
        .block(b"DATA")
        .expect("v2 TypeScript transpiled script");
    let text = std::str::from_utf8(data).expect("plaintext TypeScript DATA");
    assert!(text.starts_with("\"use strict\";"));
    assert!(text.contains("//# sourceMappingURL=data:application/json;base64,"));
    assert!(
        resource.block(b"STAT").is_some(),
        "{fixture}: script metadata block"
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_panorama_svg_data_keeps_complete_vector_markup() {
    let data = payload_without_images("pip-left.vsvg_c");
    let svg = std::str::from_utf8(&data).expect("SVG payload");
    assert!(svg.contains("<svg"));
    assert!(svg.trim_end().ends_with("</svg>"));
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_panorama_deadlock_vdata_edit_info_retains_uint32_constants() {
    let fixture = "deadlock_tarot_tiles_kv3_v5_uint32_constants.vdata_c";
    let bytes = vrf(fixture);
    let root = parsed(fixture, &bytes)
        .kv3(b"RED2")
        .expect("VData edit info")
        .expect("RED2 KV3")
        .root;
    let arguments = root
        .get("m_ArgumentDependencies")
        .and_then(Value::as_array)
        .expect("VData argument dependencies");
    assert_eq!(arguments[0].get("m_nFingerprint"), Some(&Value::UInt(0)));
    let compilers = root
        .get("m_SpecialDependencies")
        .and_then(Value::as_array)
        .expect("VData compiler dependencies");
    let version_one_compilers = compilers
        .iter()
        .filter(|compiler| compiler.get("m_nFingerprint") == Some(&Value::UInt(1)));
    assert_eq!(
        version_one_compilers.count(),
        3,
        "{fixture}: unsigned one constants"
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_panorama_deadlock_vdata_retains_tarot_tile_identity() {
    let root = data("deadlock_tarot_tiles_kv3_v5_uint32_constants.vdata_c");
    assert_eq!(
        root.get("generic_data_type").and_then(Value::as_str),
        Some("CTarotTileDefinition")
    );
    for (tile, id) in [("hero_tile", 1), ("trooper", 2)] {
        assert_eq!(
            root.get(tile)
                .and_then(|data| data.get("m_unTileDefID"))
                .and_then(Value::as_u64),
            Some(id),
            "Deadlock {tile}: numeric tile identity"
        );
    }
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_panorama_deadlock_vdata_file_line_columns_keep_typed_array_data() {
    let fixture = "deadlock_tarot_tiles_kv3_v5_uint32_constants.vdata_c";
    let bytes = vrf(fixture);
    let root = parsed(fixture, &bytes)
        .kv3(b"FLCI")
        .expect("file locations")
        .expect("FLCI KV3")
        .root;
    assert_eq!(root.get("flc_count").and_then(Value::as_u64), Some(9));
    let lines = root
        .get("flc_lines")
        .and_then(Value::as_array)
        .expect("line lane");
    let columns = root
        .get("flc_columns")
        .and_then(Value::as_array)
        .expect("column lane");
    assert_eq!(
        lines.iter().map(Value::as_i64).collect::<Option<Vec<_>>>(),
        Some(vec![2, 1, 3, 1, 1, 3, 1, 1, 1])
    );
    assert_eq!(
        columns
            .iter()
            .map(Value::as_i64)
            .collect::<Option<Vec<_>>>(),
        Some(vec![1, 21, -20, 17, -1, -16, 17, -1, 0])
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_panorama_smart_prop_path_placement_tree_retains_spacing() {
    let root = data("street_curb_01.vsmart_c");
    assert_eq!(
        root.get("generic_data_type").and_then(Value::as_str),
        Some("CSmartPropRoot")
    );
    let children = root
        .get("m_Children")
        .and_then(Value::as_array)
        .expect("smart-prop elements");
    assert_eq!(children.len(), 1);
    let node = &children[0];
    assert_eq!(
        node.get("_class").and_then(Value::as_str),
        Some("CSmartPropElement_PlaceOnPath")
    );
    assert_eq!(node.get("m_flSpacing").and_then(Value::as_f64), Some(64.0));
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave2_panorama_ntro_manifest_retains_physics_dependency() {
    let root = data("world_physics.vrman_c");
    let paths = root
        .get("m_ResourceFileNameList")
        .and_then(Value::as_array)
        .expect("NTRO manifest entries");
    assert_eq!(paths, [Value::string("maps/dota/world_physics.vphys")]);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave2_panorama_binary_manifest_retains_ordered_dependency_groups() {
    let fixture = "soundevents_manifest.vrman_c";
    let bytes = vrf(fixture);
    let resource = parsed(fixture, &bytes);
    let expected = vrf("ValidOutput/soundevents_manifest.vrman_c/DATA.txt");
    let expected = heatel::kv3::parse_text(&expected).expect("upstream decompiled manifest");
    let actual = resource
        .data()
        .unwrap_or_else(|| panic!("{fixture}: binary DATA has three authored manifest groups but Resource::data returned no tree"))
        .expect("binary resource manifest");
    assert_eq!(
        actual.get("resourceManifest"),
        expected.root.get("resourceManifest")
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave2_panorama_deadlock_vdata_flci_typed_array_keeps_encoding_identity() {
    let fixture = "deadlock_tarot_tiles_kv3_v5_uint32_constants.vdata_c";
    let bytes = vrf(fixture);
    let root = parsed(fixture, &bytes)
        .kv3(b"FLCI")
        .expect("file locations")
        .expect("FLCI KV3")
        .root;
    let lines = root.get("flc_lines").expect("FLCI line lane");
    let untyped = Value::from_array([2i64, 1, 3, 1, 1, 3, 1, 1, 1]);
    // The fixture uses v5 auxiliary-buffer array type 25 with int32 elements.
    // Its line table and an untyped array of the same values must be distinguishable.
    assert!(
        lines != &untyped,
        "{fixture}: KV3 collapsed FLCI's typed int32 auxiliary-buffer array into an ordinary array"
    );
}
