//! Compiled materials, dynamic shader expressions and glTF texture bindings.

use super::{
    conformance::{assert_basisu_bindings, glb_json},
    data, package_member, parsed, vrf, vrf_path,
};
use heatel::{
    Budget, DirSource, Vpk,
    export::ModelOptions,
    export_model,
    kv3::Value,
    material::{Material, MaterialParameter, Source2Material},
};

const CS2_PACKAGE: &str = "small_map_with_material.vpk";
const CS2_MATERIAL: &str = "materials/cs_italy/ground/tile_floor_diamond_1.vmat_c";
const CS2_MODEL: &str =
    "maps/ui/nametag/worldnodes/node000_lr0_c2_s_cb_mesh_mat0_tile_floor_diam.vmdl_c";

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_material_legacy_dota_ntro_shader_and_color_texture() {
    let fixture = "reflectivity_90b.vmat_c";
    let bytes = vrf(fixture);
    let material = Source2Material::read(&parsed(fixture, &bytes), &mut Budget::new(16 << 20))
        .expect("NTRO material");
    assert_eq!(material.shader_name(), "global_lit_simple.vfx");
    assert_eq!(
        material.texture("g_tColor"),
        Some("dev/helper/reflectivity_90b_color_tga_88186957.vtex")
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_material_cs2_italy_color_and_normal_texture_paths() {
    let bytes = package_member(CS2_PACKAGE, CS2_MATERIAL);
    let material = Source2Material::read(&parsed(CS2_MATERIAL, &bytes), &mut Budget::new(16 << 20))
        .expect("compiled Italy material");
    let textures: Vec<_> = material.textures().map(|(_, texture)| texture).collect();
    for expected in [
        "materials/cs_italy/ground/tile_floor_diamond_1_color_psd_87178d3c.vtex",
        "materials/cs_italy/ground/tile_floor_diamond_1_normal_psd_2a6f774a.vtex",
    ] {
        assert!(
            textures.contains(&expected),
            "{CS2_MATERIAL}: missing {expected}"
        );
    }
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave1_material_ktx2_model_glb_uses_basisu_texture_bindings() {
    let source = DirSource::new(vrf_path(""));
    let package = Vpk::open(&source, CS2_PACKAGE).expect("CS2 model+material package");
    let result = export_model(
        &source,
        &[&package],
        CS2_MODEL,
        &ModelOptions::new(&|name| format!("{name}.ktx2")),
    )
    .unwrap_or_else(|error| panic!("{CS2_PACKAGE}::{CS2_MODEL}: model export: {error}"));
    assert!(
        !result.textures.is_empty(),
        "the CS2 floor material must bind exported images"
    );
    assert_basisu_bindings(&glb_json(&result.glb));
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave2_material_authored_reader_preserves_dynamic_texture_bytecode() {
    let fixture = "point_worldtext_default.vmat_c";
    let bytes = vrf(fixture);
    let material = Source2Material::read(&parsed(fixture, &bytes), &mut Budget::new(16 << 20))
        .expect("world-text material");
    let expression = material
        .parameters()
        .find_map(|(name, parameter)| match parameter {
            MaterialParameter::DynamicTexture(code) if name == "g_tColor" => Some(code),
            _ => None,
        });
    assert_eq!(
        expression.map(|code| (code.len(), crc32fast::hash(code))),
        Some((6, 0xf5cc_2344))
    );
    assert!(
        material
            .render_attributes_used()
            .any(|name| name == "fontTexture")
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave1_material_projection_keeps_dynamic_texture_expression_in_extras() {
    let fixture = "point_worldtext_default.vmat_c";
    let source = data(fixture);
    let material = Material::from_vmat("dev/point_worldtext_default.vmat", &source)
        .expect("material projection");
    let expressions = source
        .get("m_dynamicTextureParams")
        .and_then(Value::as_array)
        .expect("authored dynamic texture rows");
    let extras = material.extras.as_object().expect("material extras");
    assert!(
        extras.iter().any(|(key, value)| {
            key.to_ascii_lowercase().contains("dynamic") && value.to_string().contains("g_tColor")
        }),
        "{fixture}: material extras dropped {} dynamic texture row for g_tColor",
        expressions.len()
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_material_cs2_composite_procedure_tree_survives_decode() {
    let root = data("cu_m4a4_love.vcompmat_c");
    assert_eq!(
        root.get("_class").and_then(Value::as_str),
        Some("CCompositeMaterialEditorDoc")
    );
    let points = root
        .get("m_Points")
        .and_then(Value::as_array)
        .expect("composition points");
    assert_eq!(points.len(), 1);
    let procedures = points[0]
        .get("m_vecCompositeMaterialAssemblyProcedures")
        .and_then(Value::as_array)
        .expect("composition procedures");
    assert_eq!(procedures.len(), 1);
}
