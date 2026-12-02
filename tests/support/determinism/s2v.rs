use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use heatel::face::MorphSet;
use heatel::gltf::{GltfOptions, write_glb};
use heatel::texture::{Encoding, Texture};
use heatel::{DirSource, Model, Resource, Vpk};
use serde_json::json;

use crate::{Pins, projection as project};

pub(super) fn run(pins: &mut Pins) {
    let root = std::env::var_os("HEATEL_S2V_FIXTURES_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("temp/s2v-fixtures"));
    let vrf = root.join("vrf");
    alyx_hand(pins, &vrf);
    for (name, fixture) in [
        ("alyx-vmix.json", "hlvr_mixgraph.vmix_c"),
        ("cs2-vmix.json", "cs2_main.vmix_c"),
        ("deadlock-vmix.json", "citadel_weapons.vmix_c"),
        ("deadlock-lash-choreo.json", "lash_test.vcd_c"),
        ("bvcd-v8-lzma.json", "dev_zoo.vcdlist_c"),
        ("bvcd-v17-lzma.json", "test.vcdlist_c"),
    ] {
        let data = project::resource_data(&read(&vrf, fixture));
        pins.add(name, project::bytes(project::kv3(&data)));
    }
    let hemi_oct = read(&vrf, "Textures/HemiOct_dark_grey_bk_tnormal.vtex_c");
    let normal = Texture::parse(&hemi_oct).expect("hemi-oct BC7 normal");
    pins.add("hemi-oct-bc7.png", normal.to_png().unwrap());
    let bc7 = read(&vrf, "Textures/BC7_testgrid_color_tga_2d6cc34.vtex_c");
    let bc7 = Texture::parse(&bc7).expect("native BC7 texture");
    pins.add("bc7-mips.ktx2", bc7.to_ktx2(Encoding::Srgb));
    rubick_targets(pins, &vrf);
    let barrel = read(&vrf, "explosion_barrel_kv0_lz4.vpcf_c");
    pins.add("legacy-particle.json", project::particle_system(&barrel));

    let source = DirSource::new(root.join("valvepak"));
    let package = Vpk::open(&source, "test_dir.vpk").expect("pinned ValvePak directory");
    pins.add("valvepak-index.bin", project::vpk_index(&package));
}

fn read(root: &Path, fixture: &str) -> Vec<u8> {
    let path = root.join(fixture);
    fs::read(&path).unwrap_or_else(|error| {
        panic!(
            "Cannot read {}: {error}. Run tools/fetch_s2v_fixtures.sh",
            path.display()
        )
    })
}

fn alyx_hand(pins: &mut Pins, root: &Path) {
    let fixture = "alyx_hand_left.vmdl_c";
    let bytes = read(root, fixture);
    let resource = Resource::parse(&bytes).expect("Alyx MBUF model");
    let model = Model::read(&resource).expect("Alyx hand mesh and rig");
    assert_eq!(model.meshes[0].vertices[0].len(), 9254);
    let (glb, _) = write_glb(
        &model,
        &GltfOptions {
            name: fixture,
            meshes: None,
            skeleton: true,
            materials: &HashMap::new(),
            texture_uri: &|path| format!("{path}.png"),
            clips: &[],
            generator: "heatel",
        },
    )
    .expect("Alyx hand GLB");
    pins.add("alyx-hand.glb", glb);
}

fn rubick_targets(pins: &mut Pins, root: &Path) {
    let source = DirSource::new(root);
    let package = Vpk::open(&source, "rubick_head_morph.vpk").expect("Rubick morph package");
    let read = |path| {
        package
            .read_file(&source, path)
            .unwrap_or_else(|error| panic!("{path}: {error}"))
    };
    let morph = read("models/heroes/rubick/rubick_head_model.vmorf_c");
    let atlas_path = "models/heroes/rubick/rubick_head_model_vmorf.vtex_c";
    let morph =
        MorphSet::read(&project::resource_data(&morph), atlas_path).expect("Rubick morph layout");
    let atlas =
        Texture::parse(&with_inline_mip_table(read(atlas_path))).expect("Rubick morph atlas");
    let deltas = morph
        .targets(
            &atlas.to_rgba8().expect("Rubick atlas pixels"),
            (atlas.width() as usize, atlas.height() as usize),
            672,
        )
        .expect("authored blink deltas");
    assert_eq!(deltas.len(), 2);
    pins.add("rubick-morph-targets.json", project::bytes(json!({
        "controllers": project::rows(&morph.flex.controllers, |c| json!([c.name, c.min.to_bits(), c.max.to_bits()])),
        "descriptions": morph.flex.descs,
        "targets": project::rows(&deltas, |target| json!([
            target.desc, project::vectors(&target.positions), project::vectors(&target.normals)
        ]))
    })));
}

// Like the fixture conformance test, include the size words in the compressed-mip
// extra's declared extent so the atlas is readable by the bounded VTEX importer.
fn with_inline_mip_table(mut bytes: Vec<u8>) -> Vec<u8> {
    let resource = Resource::parse(&bytes).expect("Rubick atlas envelope");
    let data = resource
        .blocks()
        .iter()
        .find(|block| &block.kind == b"DATA")
        .expect("VTEX DATA block")
        .offset as usize;
    let word = |at| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
    let table = data + 32 + word(data + 32);
    let record = (table..table + 12 * word(data + 36))
        .step_by(12)
        .find(|&row| word(row) == 4)
        .expect("compressed mip table");
    let start = record + 4 + word(record + 4);
    let extent = (4 + word(start + 4) + 4 * word(start + 8)) as u32;
    bytes[record + 8..record + 12].copy_from_slice(&extent.to_le_bytes());
    bytes
}
