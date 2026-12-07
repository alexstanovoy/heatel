//! Dota 2 map navigation grids, regional lighting zones, water/terrain/hero material looks,
//! and Fresnel LUT sampling.

use std::path::PathBuf;

use heatel::material::Material;
use heatel::{DirSource, Resource, Texture, Vpk};
use heatel_dota::find_game_dir;
use heatel_dota::gridnav::GridNav;
use heatel_dota::material::{DotaMaterialExt, sample_fresnel_lut};
use heatel_dota::world::{lighting, read_entity_lump};

fn map_package() -> (DirSource, Vpk) {
    let dota = std::env::var_os("HEATEL_DOTA_PATH").map(PathBuf::from);
    let game = find_game_dir(dota.as_deref()).expect("Dota 2 not found; set HEATEL_DOTA_PATH");
    let source = DirSource::new(game.join("maps"));
    let package = Vpk::open(&source, "dota.vpk").unwrap();
    (source, package)
}

#[test]
fn synthetic_navigation_grid_flags_are_row_major_at_negative_origin() {
    let words: [u32; 8] = [
        0xFADE_BEAD,
        64.0f32.to_bits(),
        32.0f32.to_bits(),
        32.0f32.to_bits(),
        2,
        2,
        (-1i32) as u32,
        3,
    ];
    let mut bytes: Vec<u8> = words.into_iter().flat_map(u32::to_le_bytes).collect();
    bytes.extend([0x80, 0x01, 0x81, 0x00]);
    let grid = GridNav::read(&bytes).expect("Dota GNV grid");
    assert_eq!(
        (grid.flags(-1, 3), grid.flags(0, 3)),
        (Some(0x80), Some(0x01))
    );
    assert_eq!(
        (grid.flags(-1, 4), grid.flags(0, 4)),
        (Some(0x81), Some(0x00))
    );
    assert_eq!(grid.flags(1, 3), None);
    assert!(grid.walkable(-1, 4));
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave3_world_gridnav_retains_edge_center_and_walkability() {
    let root = std::env::var_os("HEATEL_S2V_FIXTURES_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../temp/s2v-fixtures")
        });
    let bytes = std::fs::read(root.join("vrf/test_basic.gnv")).expect("test_basic.gnv fixture");
    let grid = GridNav::read(&bytes).expect("Dota navigation grid");
    assert_eq!(grid.edge, 64.0);
    assert_eq!(grid.center, [32.0, 32.0]);
    assert_eq!((grid.width, grid.height), (64, 64));
    assert_eq!(grid.min, [-32, -32]);
    assert!(grid.walkable(-32, -32));
    assert_eq!(grid.flags(-33, -32), None);
}

#[test]
#[ignore = "needs a local Dota 2 install"]
fn the_maps_grid_covers_the_playable_square_in_64_unit_cells() {
    let (source, package) = map_package();
    let nav = GridNav::read(&package.read_file(&source, "maps/dota.gnv").unwrap()).unwrap();
    assert_eq!(nav.edge, 64.0);
    assert_eq!(nav.center, [32.0, 32.0]);
    assert_eq!((nav.width, nav.height), (320, 328));
    assert_eq!(nav.min, [-160, -168]);
    assert!(nav.walkable(0, 0));
    assert!(nav.walkable(
        (-7176f32 / 64.0).floor() as i32,
        (-6658f32 / 64.0).floor() as i32
    ));
    assert!(!nav.walkable(nav.min[0], nav.min[1]));
}

#[test]
fn fresnel_lut_round_trips_synthetic_256x16_texture() {
    let expected: [[u8; 3]; 17] = [
        [139, 207, 255],
        [222, 195, 239],
        [218, 175, 218],
        [148, 155, 194],
        [75, 135, 169],
        [25, 118, 143],
        [4, 100, 114],
        [2, 82, 89],
        [0, 67, 69],
        [0, 53, 52],
        [0, 38, 39],
        [0, 27, 31],
        [0, 14, 24],
        [0, 7, 19],
        [0, 4, 16],
        [0, 2, 14],
        [0, 0, 12],
    ];
    let (w, h) = (256usize, 16usize);
    let mut rgba = vec![0u8; w * h * 4];
    let row = h / 2;
    for (i, rgb) in expected.iter().enumerate() {
        let x = if i == 16 { w - 1 } else { i * w / 16 };
        let offset = (row * w + x) * 4;
        rgba[offset..offset + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
    }
    let texture = Texture::from_rgba8(w as u32, h as u32, rgba).unwrap();
    assert_eq!(sample_fresnel_lut(&texture).unwrap(), expected);
}

#[test]
#[ignore = "requires build-6997 Dota VPKs"]
fn real_maps_export_lighting_zones_water_ground_and_fresnel_lut() {
    let raw = std::env::var_os("HEATEL_DOTA_PATH").expect("set HEATEL_DOTA_PATH");
    let game = find_game_dir(Some(&PathBuf::from(raw))).expect("Dota 2 not found");
    check_map_lighting(&game);
    check_map_materials(&game);
    check_fresnel_lut(&game);
}

fn check_map_lighting(game: &std::path::Path) {
    let maps_src = DirSource::new(game.join("maps"));
    let dota_vpk = Vpk::open(&maps_src, "dota.vpk").unwrap();
    let dota_bytes = dota_vpk
        .read_file(&maps_src, "maps/dota/entities/default_ents.vents_c")
        .unwrap();
    let dota_lump = read_entity_lump(&Resource::parse(&dota_bytes).unwrap()).unwrap();
    let dota_light = lighting(&dota_lump.entities).unwrap();
    assert_eq!(dota_light.zones.len(), 4);
    assert_eq!(dota_light.sun_dir, [66.0, 0.0]);
    assert_eq!(dota_light.spec_dir, [64.0, 283.0]);
    assert_eq!(dota_light.fog_exponent, 2.0);
    assert_eq!(dota_light.turn_secs, 5.0);
    assert_eq!(dota_light.turn, 5.0);

    let rf = &dota_light.zones[0];
    assert_eq!(rf.center, [-6784.0, -6304.0]);
    assert_eq!((rf.inner, rf.outer), (7000.0, 13000.0));
    assert_eq!(rf.day.sun, [216.0, 208.0, 207.0]);
    assert_eq!(rf.day.sun_scale, 5.0);
    assert_eq!(rf.day.fog_end, 4500.0);

    let dire = &dota_light.zones[2];
    assert_eq!(dire.day.sky, [73.0, 94.0, 200.0]);
    assert_eq!(dire.day.fog_end, 4500.0);

    let demo_dir = game.with_file_name("dota_addons").join("hero_demo/maps");
    let demo_src = DirSource::new(&demo_dir);
    let demo_vpk = Vpk::open(&demo_src, "hero_demo_main.vpk").unwrap();
    let demo_bytes = demo_vpk
        .read_file(
            &demo_src,
            "maps/hero_demo_main/entities/default_ents.vents_c",
        )
        .unwrap();
    let demo_lump = read_entity_lump(&Resource::parse(&demo_bytes).unwrap()).unwrap();
    let demo_light = lighting(&demo_lump.entities).unwrap();
    assert_eq!(demo_light.zones.len(), 2);
    assert_eq!(demo_light.zones[0].center, [-2904.0, -2320.0]);
    assert_eq!(demo_light.zones[1].center, [1920.0, 1216.0]);
}

fn check_map_materials(game: &std::path::Path) {
    let pak_src = DirSource::new(game);
    let pak = Vpk::open(&pak_src, "pak01_dir.vpk").unwrap();

    let load_mat = |path: &str| {
        let bytes = pak.read_file(&pak_src, &format!("{path}_c")).unwrap();
        let data = Resource::parse(&bytes).unwrap().data().unwrap().unwrap();
        Material::from_vmat(path, &data).unwrap()
    };

    let water = DotaMaterialExt::water_look(&load_mat("materials/water/water_generic_000.vmat"))
        .unwrap()
        .expect("water look");
    assert_eq!(water.normal_uv_scale, 500.0);
    assert_eq!(water.depth, 35.0);
    assert!((water.refraction_tint[0] - 0.34902).abs() < 1e-4);
    assert!((water.fallback_opacity - 0.875).abs() < 1e-4);

    let radiant =
        DotaMaterialExt::ground_layers(&load_mat("materials/blends/mod_radiant_000.vmat"))
            .unwrap()
            .expect("ground layers");
    assert_eq!(radiant[0].scale, 5.0);
    assert_eq!(radiant[1].scale, 3.0);
    assert_eq!(radiant[1].rotation, 7.0);
    assert_eq!(radiant[2].rotation, 8.0);
    assert_eq!(radiant[3].scale, 6.0);

    let hero =
        DotaMaterialExt::figure_look(&load_mat("materials/models/heroes/pudge/pudge2_apron.vmat"))
            .unwrap()
            .expect("figure look");
    assert_eq!(hero.rim_scale, 10.0);
    assert_eq!(hero.spec_exp, 30.0);
    assert_eq!(hero.spec_scale, 10.0);
    assert_eq!(hero.blend_full, [0.0; 6]);
}

fn check_fresnel_lut(game: &std::path::Path) {
    let pak_src = DirSource::new(game);
    let pak = Vpk::open(&pak_src, "pak01_dir.vpk").unwrap();
    let lut_bytes = pak
        .read_file(
            &pak_src,
            "materials/default/default_fresnelwarprim_tga_d9279d65.vtex_c",
        )
        .unwrap();
    let lut_tex = Texture::parse(&lut_bytes).unwrap();
    let lut = sample_fresnel_lut(&lut_tex).unwrap();
    let expected_r = [139, 222, 218, 148, 75, 25, 4, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    let expected_g = [
        207, 195, 175, 155, 135, 118, 100, 82, 67, 53, 38, 27, 14, 7, 4, 2, 0,
    ];
    let expected_b = [
        255, 239, 218, 194, 169, 143, 114, 89, 69, 52, 39, 31, 24, 19, 16, 14, 12,
    ];
    for i in 0..17 {
        assert_eq!(
            lut[i],
            [expected_r[i], expected_g[i], expected_b[i]],
            "point {i}"
        );
    }
}
