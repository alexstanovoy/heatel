//! Resource envelope, Valve KeyValues 3 wire variants, REDI/RED2 and NTRO.
//! See upstream Tests/Formats/KeyValuesTest.cs and Tests/Resources/ResourceEditInfoTest.cs.

use super::{data, parsed, vrf};
use heatel::kv3::{self, Document, Value};

fn binary(fixture: &str, block: &[u8; 4]) -> Document {
    let bytes = vrf(fixture);
    parsed(fixture, &bytes)
        .kv3(block)
        .expect("fixture block must exist")
        .unwrap_or_else(|error| panic!("{fixture} {block:?} KV3: {error}"))
}

fn entity_rows(value: &Value) -> &[Value] {
    value
        .get("m_entityKeyValues")
        .and_then(Value::as_array)
        .expect("m_entityKeyValues array")
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_resource_kv3_legacy_entity_records() {
    let doc = binary("default_ents_kv3_v0.vents_c", b"DATA");
    let rows = entity_rows(&doc.root);
    assert_eq!(rows.len(), 22);
    let record = rows[0].get("m_keyValuesData").and_then(Value::as_blob);
    assert_eq!(record.map(<[u8]>::len), Some(261));
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_resource_kv3_v1_lz4_entity_records() {
    let doc = binary("default_ents_kv3_v1.vents_c", b"DATA");
    let rows = entity_rows(&doc.root);
    assert_eq!(rows.len(), 11);
    let record = rows[0].get("m_keyValuesData").and_then(Value::as_blob);
    assert_eq!(record.map(<[u8]>::len), Some(340));
}

fn check_lut(fixture: &str, second_red: u8) {
    let root = binary(fixture, b"DATA").root;
    let dimension = root
        .get("m_nColorCorrectionVolumeDim")
        .and_then(Value::as_usize);
    let lut = root
        .get("m_colorCorrectionVolumeData")
        .and_then(Value::as_blob)
        .expect("RGBA lookup table must remain a blob");
    assert_eq!(dimension, Some(32), "{fixture}");
    assert_eq!(lut.len(), 131_072, "{fixture}");
    assert_eq!(lut[..8], [0, 0, 0, 255, second_red, 0, 0, 255], "{fixture}");
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_resource_kv3_v1_uncompressed_lut_bytes() {
    check_lut("a1_eli_corridor_kv3_v1_uncompressed.vpost_c", 8);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_resource_kv3_v2_uncompressed_lut_bytes() {
    check_lut("ascent_zoom_kv3_v2_uncompressed.vpost_c", 2);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_resource_kv3_v2_lz4_model_identity() {
    let root = binary("diretide_intro_layout_kv3_v2_lz4.vmdl_c", b"DATA").root;
    assert!(
        root.get("m_name")
            .and_then(Value::as_str)
            .is_some_and(|name| name.ends_with("/diretide_intro_layout.vmdl")),
        "v2 LZ4 DATA must recover the authored model path"
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_resource_kv3_v2_zstd_anim_count() {
    let root = binary("axolotl_anim_model_kv3_v2_zstd.vmdl_c", b"ANIM").root;
    let animations = root.get("m_animArray").and_then(Value::as_array);
    assert_eq!(animations.map(<[Value]>::len), Some(11));
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_resource_kv3_v3_uncompressed_lut_bytes() {
    check_lut("ar_dizzy_kv3_v3_uncompressed.vpost_c", 7);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_resource_kv3_v3_lz4_material_identity() {
    let root = binary("compute_reactive_mask_kv3_v3_lz4.vmat_c", b"DATA").root;
    assert_eq!(
        root.get("m_materialName").and_then(Value::as_str),
        Some("materials/dev/compute_reactive_mask.vmat")
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_resource_kv3_v3_zstd_anim_count() {
    let root = binary("aw_ti9_gargoyle_collision_kv3_v3_zstd.vmdl_c", b"ANIM").root;
    let animations = root.get("m_animArray").and_then(Value::as_array);
    assert_eq!(animations.map(<[Value]>::len), Some(3));
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_resource_kv3_v4_uncompressed_lut_bytes() {
    // The upstream BinaryKV3FixtureSerializationCases reference expects 131072 blob bytes.
    check_lut("basepostprocess_kv3_v4_uncompressed.vpost_c", 6);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_resource_kv3_v4_lz4_physics_blobs() {
    fn blob_totals(value: &Value) -> (usize, usize) {
        if let Some(bytes) = value.as_blob() {
            return (1, bytes.len());
        }
        let mut totals = (0, 0);
        let mut add = |value: &Value| {
            let (count, bytes) = blob_totals(value);
            totals.0 += count;
            totals.1 += bytes;
        };
        if let Some(values) = value.as_array() {
            values.iter().for_each(&mut add);
        }
        if let Some(object) = value.as_object() {
            object.iter().for_each(|(_, value)| add(value));
        }
        totals
    }

    let root = binary("piece_kv3_v4.vmdl_c", b"PHYS").root;
    assert_eq!(blob_totals(&root), (7, 1378));
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_resource_kv3_v4_zstd_entity_count() {
    let root = binary("default_ents_kv3_v4_zstd.vents_c", b"DATA").root;
    assert_eq!(entity_rows(&root).len(), 2064);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_resource_kv3_v5_uncompressed_lut_bytes() {
    check_lut(
        "ze_biohazard2_sewer_004_kv3_v5_uncompressed_blocks.vpost_c",
        8,
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_resource_kv3_v5_lz4_and_uncompressed_ctrl_are_equivalent() {
    let raw = binary("unnamed_15451_kv3_v5_uncompressed.vmdl_c", b"CTRL");
    let lz4 = binary("unnamed_15453_kv3_v5_lz4.vmdl_c", b"CTRL");
    assert_eq!(raw, lz4, "same CTRL values across codecs");
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_resource_kv3_v5_zstd_graph_nodes() {
    let root = binary("slork_kv3_v5_zstd.vanmgrph_c", b"DATA").root;
    let nodes = root
        .get("m_pSharedData")
        .and_then(|data| data.get("m_nodes"))
        .and_then(Value::as_array)
        .expect("the AnimGraph shared-data node table");
    assert_eq!(nodes.len(), 450);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave1_resource_kv3_text_full_blob_matches_reference() {
    let [lf, crlf] = [
        "KeyValues/KeyValues3_LF.kv3",
        "KeyValues/KeyValues3_CRLF.kv3",
    ]
    .map(|path| {
        let root = kv3::parse_text(&vrf(path))
            .unwrap_or_else(|error| panic!("{path}: full KV3 text: {error}"))
            .root;
        assert_eq!(
            root.get("multiLineStringValue").and_then(Value::as_str),
            Some(concat!(
                "First line of a multi-line string literal.\n",
                "Second line of a multi-line string literal."
            )),
            "{path}"
        );
        root
    });
    assert_eq!(
        lf.get("binaryBlobValue").and_then(Value::as_blob),
        Some(b"Hello, this is a test binary blob value!".as_slice()),
        "KeyValues3_LF.kv3: authored blob bytes"
    );
    assert!(crlf.get("binaryBlobValue").is_none());
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave1_resource_kv3_text_escape_sequences() {
    let path = "KeyValues/EscapeSequenceTest_Input.kv3";
    let root = kv3::parse_text(&vrf(path))
        .unwrap_or_else(|error| panic!("{path}: single quote and other Source 2 escapes: {error}"))
        .root;
    assert_eq!(
        root.get("escape_sequnces").and_then(Value::as_str),
        Some("ABC \r\t\u{b}\u{8}\r\u{c}\u{7}\\?'\"")
    );
}

fn text_fixture_field(key: &str) -> (String, String) {
    let source = String::from_utf8(vrf("KeyValues/KeyValues3_LF.kv3")).expect("fixture UTF-8");
    let header = source.lines().next().expect("KV3 text header").to_owned();
    let assignment = source
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with(key))
        .unwrap_or_else(|| panic!("KeyValues3_LF.kv3: missing {key}"))
        .to_owned();
    (header, assignment)
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave2_resource_kv3_text_format_guid_is_retained() {
    let (header, assignment) = text_fixture_field("intValue");
    let root = kv3::parse_text(format!("{header}\n{{ {assignment} }}").as_bytes())
        .expect("KV3 text preamble and scalar");
    assert_eq!(
        root.format,
        [
            0x7c, 0x16, 0x12, 0x74, 0xe9, 0x06, 0x98, 0x46, 0xaf, 0xf2, 0xe6, 0x3e, 0xb5, 0x90,
            0x37, 0xe7
        ],
        "KeyValues3_LF.kv3: generic format GUID uses the binary GUID byte order"
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave2_resource_kv3_resource_flag_distinguishes_a_string() {
    let (header, assignment) = text_fixture_field("stringThatIsAResourceReference");
    let flagged = format!("{header}\n{{ {assignment} }}");
    let plain = flagged.replace("resource:", "");
    let flagged = kv3::parse_text(flagged.as_bytes()).expect("resource-flagged KV3");
    let plain = kv3::parse_text(plain.as_bytes()).expect("unflagged KV3");
    assert!(
        flagged.root != plain.root,
        "KeyValues3_LF.kv3: flagged resource and plain string collapse to the same public KV3 value"
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave2_resource_red2_preserves_optional_input_dependencies() {
    let red2 = binary("dynamic_images_ui_misc.vpdi_c", b"RED2").root;
    let inputs = red2
        .get("m_InputDependencies")
        .and_then(Value::as_array)
        .expect("RED2 input dependencies");
    let optional = &inputs[2];
    assert_eq!(
        optional.get("m_RelativeFilename").and_then(Value::as_str),
        Some("panorama/images/stats_cards/stats_card_banner_0.txt")
    );
    assert_eq!(optional.get("m_bOptional"), Some(&Value::Bool(true)));
    assert_eq!(optional.get("m_bFileExists"), Some(&Value::Bool(false)));
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave2_resource_redi_exposes_child_dependency_records_as_bytes() {
    let fixture = "alchemist.vmdl_c";
    let bytes = vrf(fixture);
    let resource = parsed(fixture, &bytes);
    let redi = resource.block(b"REDI").expect("legacy edit-info block");
    // REDI table entry 6 addresses the child-resource records. Read only that
    // subtable so this assertion checks exact bytes exposed by Resource::block.
    let section = 6 * 8;
    let offset = u32::from_le_bytes(redi[section..section + 4].try_into().unwrap()) as usize;
    let count = u32::from_le_bytes(redi[section + 4..section + 8].try_into().unwrap());
    assert_eq!(count, 3);
    let names = [
        "models/heroes/alchemist/alchemist_model.vmesh",
        "models/heroes/alchemist/alchemist_lod.vmesh",
        "models/heroes/alchemist/asset_sequences_e7fec448.vagrp",
    ];
    for (index, expected) in names.into_iter().enumerate() {
        let record = section + offset + index * 16;
        let id = u64::from_le_bytes(redi[record..record + 8].try_into().unwrap());
        let name_offset =
            u32::from_le_bytes(redi[record + 8..record + 12].try_into().unwrap()) as usize;
        let name = std::ffi::CStr::from_bytes_until_nul(&redi[record + 8 + name_offset..])
            .expect("REDI child resource C string");
        assert_eq!(name.to_str(), Ok(expected));
        assert_ne!(id, 0, "{expected}: REDI child id");
    }
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave2_resource_rerl_preserves_alchemist_external_reference_order() {
    let fixture = "alchemist.vmdl_c";
    let bytes = vrf(fixture);
    let refs = parsed(fixture, &bytes)
        .external_refs()
        .expect("Alchemist RERL");
    let names: Vec<_> = refs.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "models/heroes/alchemist/alchemist_model.vmesh",
            "models/heroes/alchemist/alchemist_lod.vmesh",
            "models/heroes/alchemist/asset_sequences_e7fec448.vagrp",
        ]
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave2_resource_ntro_resolves_bloom_enum() {
    let root = data("a1_intro_world_courtyard.vpost_c");
    assert_eq!(
        root.get("m_bloomParams")
            .and_then(|bloom| bloom.get("m_blendMode"))
            .and_then(Value::as_str),
        Some("BLOOM_BLEND_SCREEN")
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave2_resource_ntro_resolves_nested_material_texture_reference() {
    let root = data("reflectivity_90b.vmat_c");
    let textures = root
        .get("m_textureParams")
        .and_then(Value::as_array)
        .expect("NTRO material textures");
    assert_eq!(textures.len(), 1);
    assert_eq!(
        textures[0].get("m_pValue").and_then(Value::as_str),
        Some("dev/helper/reflectivity_90b_color_tga_88186957.vtex")
    );
}
