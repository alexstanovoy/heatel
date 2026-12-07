use std::fs;
use std::path::PathBuf;

use heatel::export::{ExportedModel, ModelOptions, export_model, read_from};
use heatel::items_game::{self, ModifierKind};
use heatel::panorama::{self, SourceKind};
use heatel::particle::Snapshot;
use heatel::physics::Physics;
use heatel::sound::{Sound, SoundFormat};
use heatel::texture::{Encoding, PixelFormat, Role, Texture};
use heatel::tooltips::{Wanted, tooltips};
use heatel::world::{WorldOptions, export_world};
use heatel::{Budget, DirSource, Resource, Vpk, find_game_dir, portraits, shops};
use serde_json::json;

use crate::{Pins, conformance::glb_json, projection as project};

const PUDGE: &str = "models/heroes/pudge/pudge.vmdl_c";
const LION: &str = "models/heroes/lion/lion.vmdl_c";
const GYRO: &str = "models/heroes/gyro/gyro.vmdl_c";
const RUBICK: &str = "models/heroes/rubick/rubick.vmdl_c";

pub(super) fn run(pins: &mut Pins) {
    let install = Install::open();
    models_and_textures(pins, &install);
    world(pins, &install);
    audio(pins, &install);
    particles_and_panorama(pins, &install);
    presentation(pins, &install);
}

struct Install {
    source: DirSource,
    dota: Vpk,
    core: Vpk,
}

impl Install {
    fn open() -> Self {
        let path = std::env::var_os("HEATEL_DOTA_PATH").map(PathBuf::from);
        let game = find_game_dir(path.as_deref()).expect("set HEATEL_DOTA_PATH to Dota build 6997");
        let steam = fs::read_to_string(game.join("steam.inf")).expect("Dota's steam.inf");
        assert!(
            steam.lines().any(|line| line == "ClientVersion=6997"),
            "Dota output pins require ClientVersion=6997 in steam.inf"
        );
        let source = DirSource::new(game.parent().expect("Dota game root"));
        let dota = Vpk::open(&source, "dota/pak01_dir.vpk").expect("Dota package index");
        let core = Vpk::open(&source, "core/pak01_dir.vpk").expect("core package index");
        Self { source, dota, core }
    }

    fn read(&self, path: &str) -> Vec<u8> {
        read_from(&self.source, &[&self.dota, &self.core], path)
            .unwrap_or_else(|error| panic!("{path}: {error}"))
    }

    fn export(&self, path: &str, anims: &[&str]) -> ExportedModel {
        export_model(
            &self.source,
            &[&self.dota, &self.core],
            path,
            &ModelOptions {
                skeleton: true,
                anims,
                ..ModelOptions::new(&|path| format!("{path}.ktx2"))
            },
        )
        .unwrap_or_else(|error| panic!("{path}: model export: {error}"))
    }
}

fn models_and_textures(pins: &mut Pins, install: &Install) {
    let pudge = install.export(PUDGE, &["idle"]);
    let images = &pudge.textures;
    assert!(!images.is_empty());
    for (role, stem, png_name, ktx_name) in [
        (
            Role::Colour,
            "pudge2_body_color_",
            "pudge-body-colour.png",
            "pudge-body-colour-uastc.ktx2",
        ),
        (
            Role::Normal,
            "pudge2_body_normal_",
            "pudge-body-normal.png",
            "pudge-body-normal-uastc.ktx2",
        ),
    ] {
        let image = images
            .iter()
            .find(|image| image.role == role && image.vtex.contains(stem))
            .unwrap_or_else(|| panic!("Pudge body image {stem}"));
        let texture =
            Texture::parse(&install.read(&format!("{}_c", image.vtex))).expect("Pudge VTEX");
        let png = image.to_png(&texture).expect("Pudge PNG export");
        let ktx2 = image.to_ktx2(&texture).expect("Pudge UASTC export");
        pins.add(png_name, png);
        pins.add(ktx_name, ktx2);
    }
    pins.add(
        "pudge-images.json",
        project::bytes(project::textures(images)),
    );
    pins.add("pudge.glb", pudge.glb);

    let lion = install.export(LION, &["loadout_spawn"]);
    let doc = glb_json(&lion.glb);
    assert_eq!(doc["animations"][0]["name"], "loadout_spawn");
    assert!(
        doc["animations"][0]["channels"]
            .as_array()
            .unwrap()
            .iter()
            .any(|channel| channel["target"]["path"] == "weights")
    );
    pins.add("lion-morph.glb", lion.glb);
    let rotor = [
        "rattle_loop",
        "rattle_loop_02",
        "guns_rattle_loop",
        "guns_rattle_loop02",
    ];
    let gyro = install.export(GYRO, &rotor);
    assert_eq!(
        gyro.clips
            .iter()
            .map(|clip| clip.name.as_str())
            .collect::<Vec<_>>(),
        rotor
    );
    pins.add("gyrocopter-additive.glb", gyro.glb);
    pins.add("rubick.glb", install.export(RUBICK, &["idle"]).glb);

    let image = install.read("materials/particle/lycan/lycan_wolf_mark_01.vtex_c");
    let bc7 = Texture::parse(&image).expect("Lycan mark BC7");
    assert_eq!(bc7.format(), PixelFormat::Bc7);
    pins.add("lycan-mark-bc7.ktx2", bc7.to_ktx2(Encoding::Srgb));
    pins.add("lycan-mark-bc7.png", bc7.to_png().unwrap());
}

fn world(pins: &mut Pins, install: &Install) {
    let map = Vpk::open(&install.source, "dota/maps/creeptests.vpk").expect("Creeptests map");
    let options = WorldOptions {
        band: None,
        exclude: &[],
        layered_shaders: &["multiblend.vfx", "water_dota.vfx"],
        scene: "creeptests",
        bin_uri: "creeptests.bin",
        texture_uri: &|path| format!("{path}.png"),
        generator: "heatel",
    };
    let world = export_world(
        &install.source,
        &[&map, &install.dota, &install.core],
        "maps/creeptests/world.vwrld_c",
        &options,
    )
    .expect("Creeptests world export");
    pins.add("creeptests.gltf", world.gltf);
    pins.add("creeptests.bin", world.bin);
    pins.add("creeptests-export.json", project::bytes(json!({
        "images": project::textures(&world.textures),
        "layers": world.layers,
        "skipped": project::rows(&world.skipped_models, |model| json!([model.path, model.reason])),
    })));
    let bytes = map
        .read_file(&install.source, "maps/creeptests/world_physics.vphys_c")
        .unwrap();
    let data = project::resource_data(&bytes);
    let collision =
        Physics::from_document_root(&data, &mut Budget::default()).expect("map collision");
    assert!(!collision.meshes.is_empty());
    pins.add(
        "creeptests-physics.json",
        project::bytes(project::physics(&collision)),
    );
}

fn audio(pins: &mut Pins, install: &Install) {
    let lotus = install.read("sounds/items/lotus_pool_channel.vsnd_c");
    let sound = Sound::parse(&lotus, &mut Budget::default()).expect("looped Lotus Pool sound");
    assert_eq!(sound.format(), SoundFormat::Wav);
    assert!(sound.looping());
    pins.add("lotus-pool-channel.wav", sound.file().into_owned());
    for (name, path) in [
        ("voice-vmix.json", "sounds/graphs/__main__.vsnd_c"),
        (
            "voice-switch.json",
            "sounds/containers/random_switch.vsnd_c",
        ),
    ] {
        let input = install.read(path);
        let sound = Sound::parse(&input, &mut Budget::default()).expect("voice container");
        pins.add(name, project::voice_graph(&sound));
    }
}

fn particles_and_panorama(pins: &mut Pins, install: &Install) {
    let particle = install.read("particles/units/heroes/hero_pudge/pudge_rot.vpcf_c");
    pins.add(
        "pudge-rot-particle.json",
        project::particle_system(&particle),
    );
    let snapshot =
        install.read("particles/models/heroes/muerta/muerta_ult/muerta_leg_l_fx.vsnap_c");
    let snapshot = Snapshot::read(&Resource::parse(&snapshot).unwrap()).expect("Muerta SNAP");
    pins.add(
        "muerta-ten-stream-snapshot.json",
        project::bytes(project::snapshot(&snapshot)),
    );

    let layout = install.read("panorama/layout/dashboard_background_map_update_2023.vxml_c");
    let layout = panorama::read_layout(&layout).expect("Dota compiled layout");
    pins.add(
        "dashboard-layout.json",
        project::bytes(project::layout(&layout)),
    );
    let style = install.read("panorama/hud_skins/aghanims_labyrinth_2021/hud_skin_fx.vcss_c");
    let style = panorama::read_style(&style).expect("Dota style with SrMa");
    assert!(!style.source_map.is_empty());
    pins.add(
        "hud-skin-style.json",
        project::bytes(project::style(&style)),
    );
    for (name, path, kind) in [
        (
            "panorama-js.json",
            "panorama/scripts/custom_ui_container_gameinfo.vjs_c",
            SourceKind::JavaScript,
        ),
        (
            "panorama-svg.json",
            "panorama/images/compendium/international2024/crown.vsvg_c",
            SourceKind::Svg,
        ),
    ] {
        pins.add(name, project::panorama_source(&install.read(path), kind));
    }
}

fn presentation(pins: &mut Pins, install: &Install) {
    pins.add("tooltips.json", tooltips_for_heroes(install));
    pins.add("shops.json", shop_catalog(install));
    pins.add("portraits.json", portrait_framing(install));
    let script = install.read("scripts/items/items_game.txt");
    let items = items_game::read_hero_items(&script).expect("Dota hero cosmetics");
    assert!(items.len() > 10_000);
    pins.add(
        "items-game.json",
        project::bytes(json!(project::rows(&items, |item| {
            let modifiers = project::rows(&item.modifiers, |modifier| {
                let kind = match &modifier.kind {
                    ModifierKind::ParticleCreate => json!("particle_create"),
                    ModifierKind::Particle => json!("particle"),
                    ModifierKind::ParticleControlPoint => json!("particle_control_point"),
                    ModifierKind::Sound => json!("sound"),
                    ModifierKind::Activity => json!("activity"),
                    ModifierKind::Other(name) => json!(["other", name]),
                };
                json!([kind, modifier.asset, modifier.modifier, modifier.extra])
            });
            json!([
                item.id,
                item.name,
                item.prefab,
                item.slot,
                item.model,
                item.particle_folder,
                item.heroes,
                modifiers
            ])
        }))),
    );
}

fn tooltips_for_heroes(install: &Install) -> Vec<u8> {
    let wanted = Wanted {
        names: [
            "pudge_meat_hook",
            "item_blink",
            "lion_impale",
            "rubick_spell_steal",
        ]
        .map(str::to_owned)
        .to_vec(),
        heroes: ["rubick", "pudge", "lion"].map(str::to_owned).to_vec(),
    };
    let sources: Vec<_> = wanted
        .sources()
        .iter()
        .map(|path| install.read(path))
        .collect();
    let scripts: Vec<_> = sources[1..].iter().map(Vec::as_slice).collect();
    let output = tooltips(&wanted, &sources[0], &scripts).expect("Dota item and ability tooltips");
    assert_eq!(output.len(), wanted.names.len());
    project::bytes(json!(
        output
            .iter()
            .map(|(name, tip)| json!([
                name,
                tip.name,
                tip.description,
                tip.lore,
                tip.notes,
                tip.aliases,
                tip.values,
                tip.cost,
                tip.cooldown,
                tip.mana,
                tip.range,
                tip.labels,
            ]))
            .collect::<Vec<_>>()
    ))
}

fn shop_catalog(install: &Install) -> Vec<u8> {
    let catalog = shops::catalog(
        &install.read("scripts/shops.txt"),
        &install.read("scripts/npc/items.txt"),
        &install.read("scripts/npc/neutral_items.txt"),
    )
    .expect("Dota shop catalog");
    assert!(!catalog.recipes.is_empty());
    let choices = |choice: &shops::NeutralChoice| json!([choice.item, choice.weight]);
    project::bytes(json!({
        "categories": project::rows(&catalog.categories, |category| json!([category.name, category.items])),
        "items": catalog.items.iter().map(|(name, item)| json!([
            name, item.id, item.cost, item.purchasable, item.recipe, item.secret_shop,
            item.neutral_trinket, item.neutral_enhancement, item.neutral_token_tier, item.tags,
        ])).collect::<Vec<_>>(),
        "recipes": catalog.recipes.iter().map(|(name, recipes)| json!([
            name, project::rows(recipes, |recipe| json!([
                recipe.item, recipe.result, recipe.consumes_charges,
                project::rows(&recipe.alternatives, |alt| json!([
                    alt.key, project::rows(&alt.components, |part| json!([part.item, part.marked])),
                ])),
            ])),
        ])).collect::<Vec<_>>(),
        "neutral_tiers": project::rows(&catalog.neutral_tiers, |tier| json!([
            tier.number, tier.start_time, tier.trinket_options, tier.enhancement_options,
            tier.craft_cost, tier.recraft_cost, tier.xp_bonus,
            project::rows(&tier.pools, |pool| json!([pool.name, pool.options, project::rows(&pool.items, choices)])),
            project::rows(&tier.enhancements, |group| json!([group.name, project::rows(&group.items, choices)])),
        ])),
        "madstone_no_limit_time": catalog.madstone_no_limit_time,
    }))
}

fn portrait_framing(install: &Install) -> Vec<u8> {
    let wanted = [
        ("Rubick", RUBICK),
        ("Pudge", PUDGE),
        ("Lion", LION),
        ("Gyrocopter", GYRO),
    ]
    .map(|(label, path)| (label, path.strip_suffix("_c").unwrap()));
    let framed = portraits::framings(&install.read("scripts/npc/portraits.txt"), &wanted)
        .expect("Dota portrait framings");
    assert!(!framed.framings.is_empty());
    let refusal = |refusal: &portraits::Refusal| json!([refusal.label, refusal.why]);
    project::bytes(json!({
        "framings": project::rows(&framed.framings, |framing| {
            let camera = &framing.camera;
            let light = &framing.light;
            json!([
                framing.label, framing.hide_particles,
                [camera.position.map(f32::to_bits), camera.angles.map(f32::to_bits)],
                [camera.fov.to_bits(), camera.far.to_bits()],
                [
                    light.position.map(f32::to_bits), light.angles.map(f32::to_bits),
                    light.color.map(f32::to_bits), light.ambient.map(f32::to_bits),
                    light.ambient_direction.map(f32::to_bits), light.shadow.map(f32::to_bits),
                ],
                [
                    light.fov.to_bits(), light.distance.to_bits(), light.scale.to_bits(),
                    light.ambient_scale.to_bits(), light.shadow_scale.to_bits(),
                ],
                framing.background.as_ref().map(|back| json!([back.material, project::vectors(&back.tints)])),
            ])
        }),
        "refused": project::rows(&framed.refused, refusal),
        "left_out": project::rows(&framed.left_out, refusal),
    }))
}
