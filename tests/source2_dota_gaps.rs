//! Import regressions from Dota 2 7.42a, Steam build 6997.
//!
//! Each fixture is read from the install at runtime. Authored values come from the
//! resource's wire fields or independent GLB, RIFF and ValveResourceFormat contracts.

#[path = "support/source2_conformance.rs"]
mod conformance;
#[path = "support/wire_builders.rs"]
mod wire;

use std::collections::HashMap;
use std::fmt::Display;
use std::path::PathBuf;
use std::sync::OnceLock;

use heatel::anim::AnimationSet;
use heatel::export::{ExportedModel, ModelOptions};
use heatel::gltf::{GltfOptions, write_glb};
use heatel::keyvalues::{Kv, parse_ordered};
use heatel::kv3::{Value, parse_text};
use heatel::locate::install_in;
use heatel::material::{Material, Source2Material};
use heatel::panorama::{layout_from_kv3, read_style};
use heatel::particle::Snapshot;
use heatel::physics::Physics;
use heatel::sound::{Lipsync, SoundEventGraph, SoundFormat, read_sound_events};
use heatel::texture::{VTex, VTexFormat};
use heatel::world::{EntityLump, WorldDescriptors};
use heatel::{Budget, DirSource, Model, Resource, Sound, Vpk, export_model};
use serde_json::{Value as Json, json};

use conformance::{
    assert_basisu_bindings, assert_gltf_buffers, assert_gltf_mesh_primitives, glb_json,
    wav_sample_loop,
};

const DOTA: &str = "dota/pak01_dir.vpk";
const CORE: &str = "core/pak01_dir.vpk";
const PUDGE: &str = "models/heroes/pudge/pudge.vmdl_c";
const INVISIBLEBOX: &str = "models/development/invisiblebox.vmdl_c";
const DEBUT_ENV: &str = "models/heroes/antimage_female/debut/debut_env.vmdl_c";
const LOTUS_SOUND: &str = "sounds/items/lotus_pool_channel.vsnd_c";
const ERROR_PACKAGE: &str = "core/maps/error.vpk";
const ANNIVERSARY_PACKAGE: &str = "dota/maps/backgrounds/dashboard_background_10th_anniversary.vpk";
const ANNIVERSARY_ENTITIES: &str =
    "maps/backgrounds/dashboard_background_10th_anniversary/entities/default_ents.vents_c";
const ERROR_ENTITIES: &str = "maps/error/default_ents.vents_c";

struct DotaInstall {
    game: PathBuf,
    source: DirSource,
    main: OnceLock<Vpk>,
    core: OnceLock<Vpk>,
}

impl DotaInstall {
    fn open_package(&self, package: &str) -> Vpk {
        required(Vpk::open(&self.source, package), package)
    }

    fn main(&self) -> &Vpk {
        self.main.get_or_init(|| self.open_package(DOTA))
    }

    fn core(&self) -> &Vpk {
        self.core.get_or_init(|| self.open_package(CORE))
    }

    fn read(&self, package: &str, path: &str) -> Vec<u8> {
        let bytes = match package {
            DOTA => self.main().read_file(&self.source, path),
            CORE => self.core().read_file(&self.source, path),
            _ => self.open_package(package).read_file(&self.source, path),
        };
        required(bytes, format_args!("{package}::{path}"))
    }

    fn loose(&self, path: &str) -> Vec<u8> {
        required(std::fs::read(self.game.join(path)), path)
    }

    fn export(&self, path: &str, options: &ModelOptions<'_>) -> ExportedModel {
        required(
            export_model(&self.source, &[self.main(), self.core()], path, options),
            format_args!("{DOTA}::{path}"),
        )
    }
}

fn install() -> &'static DotaInstall {
    static INSTALL: OnceLock<DotaInstall> = OnceLock::new();
    INSTALL.get_or_init(|| {
        let folder =
            PathBuf::from(std::env::var_os("HEATEL_DOTA_PATH").expect("set HEATEL_DOTA_PATH"));
        let dota = install_in(&folder).expect("HEATEL_DOTA_PATH must point to the Dota 2 install");
        let game = dota
            .game
            .parent()
            .expect("Dota game directory")
            .to_path_buf();
        DotaInstall {
            source: DirSource::new(&game),
            game,
            main: OnceLock::new(),
            core: OnceLock::new(),
        }
    })
}

#[track_caller]
fn required<T>(result: Result<T, impl Display>, context: impl Display) -> T {
    result.unwrap_or_else(|error| panic!("{context}: {error}"))
}

fn data(resource: &Resource<'_>, path: &str) -> Value {
    required(
        resource
            .data()
            .unwrap_or_else(|| panic!("{path}: expected structured DATA")),
        path,
    )
}

fn kv3(resource: &Resource<'_>, block: &[u8; 4]) -> Value {
    let label = String::from_utf8_lossy(block);
    required(
        resource
            .kv3(block)
            .unwrap_or_else(|| panic!("{label}: expected KV3 block")),
        label,
    )
    .root
}

fn rows<'a>(root: &'a Value, key: &str) -> &'a [Value] {
    root.get(key).map_or(&[], Value::slice)
}

fn string<'a>(root: &'a Value, key: &str) -> Option<&'a str> {
    root.get(key).and_then(Value::as_str)
}

// Wave 1. Supported-path regressions.

#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p0_1_large_crownfall_and_ringmaster_models_fit_default_import() {
    let paths = [
        "models/events/crownfall/shmup_shooting/shmup_interior.vmdl_c",
        "models/events/crownfall/shmup_shooting/shmup_lava_cave_env.vmdl_c",
        "models/heroes/ringmaster/debut/ringmaster_debut_env.vmdl_c",
    ];
    let mut failures = Vec::new();
    for path in paths {
        let bytes = install().read(DOTA, path);
        let resource = required(Resource::parse(&bytes), path);
        match Model::read(&resource) {
            Ok(model) => {
                if !model
                    .meshes
                    .iter()
                    .any(|mesh| mesh.primitives.iter().any(|draw| !draw.indices.is_empty()))
                {
                    failures.push(format!("{path}: default import lost all triangle draws"));
                }
            }
            Err(error) => failures.push(format!("{path}: {error}")),
        }
    }
    assert!(
        failures.is_empty(),
        "default Model::read must import all three authored models\n{}",
        failures.join("\n")
    );
}

#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p0_1_drow_arcana_pedestal_300_flexes() {
    let path = "models/items/drow/drow_arcana/drow_arcana_pedestal.vmdl_c";
    let bytes = install().read(DOTA, path);
    let resource = required(Resource::parse(&bytes), path);
    let model = required(
        Model::read(&resource),
        format_args!("{path} must retain 300 authored flexes"),
    );
    let count = model
        .meshes
        .iter()
        .filter_map(|mesh| mesh.morph.as_ref())
        .map(|morph| morph.flex.descs.len())
        .max();
    assert_eq!(count, Some(300), "{path}: largest mesh flex table");
}

fn geometry_glb(path: &str) -> Json {
    let bytes = install().read(DOTA, path);
    let resource = required(Resource::parse(&bytes), path);
    let model = required(Model::read(&resource), path);
    assert!(
        model.meshes.iter().all(|mesh| mesh.primitives.is_empty()),
        "{path}: no-draw fixture"
    );
    let (glb, _) = required(
        write_glb(
            &model,
            &GltfOptions {
                name: path,
                meshes: None,
                skeleton: false,
                materials: &HashMap::new(),
                texture_uri: &png_uri,
                clips: &[],
                generator: "heatel conformance",
            },
        ),
        format_args!("{path}: export must produce valid glTF 2.0 for no-draw model"),
    );
    glb_json(&glb)
}

// Fixture: INVISIBLEBOX.
#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p0_2_no_draw_models_produce_valid_gltf2_glb() {
    assert_gltf_mesh_primitives(&geometry_glb(INVISIBLEBOX));
}

// Fixture: DEBUT_ENV.
#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p0_2_debut_env_glb_omits_empty_mesh_primitives() {
    assert_gltf_mesh_primitives(&geometry_glb(DEBUT_ENV));
}

// Fixture: DEBUT_ENV.
#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p0_2_no_draw_glb_omits_zero_length_buffers() {
    assert_gltf_buffers(&geometry_glb(DEBUT_ENV));
}

fn png_uri(path: &str) -> String {
    format!("{path}.png")
}

fn ktx2_uri(path: &str) -> String {
    format!("{path}.ktx2")
}

// Fixture: PUDGE.
#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p0_2_ktx2_glb_uses_khr_texture_basisu() {
    let exported = install().export(PUDGE, &ModelOptions::new(&ktx2_uri));
    assert_basisu_bindings(&glb_json(&exported.glb));
}

// Fixture: PUDGE and its exported base-color texture.
#[cfg(feature = "encode")]
#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p0_2_ktx2_gltf_payload_uses_a_basis_universal_color_model() {
    let dota = install();
    let export = dota.export(PUDGE, &ModelOptions::new(&ktx2_uri));
    let image = export
        .textures
        .iter()
        .find(|image| {
            image.role == heatel::texture::Role::Colour && image.vtex.contains("pudge2_body_color_")
        })
        .expect("Pudge has a body color binding");
    let path = format!("{}_c", image.vtex);
    let bytes = required(
        heatel::read_from(&dota.source, &[dota.main(), dota.core()], &path),
        &path,
    );
    let texture = required(heatel::Texture::parse(&bytes), &path);
    let ktx2 = required(image.to_ktx2(&texture), &path);
    let payload = required(ktx2::Reader::new(&ktx2), &path);
    assert!(
        matches!(
            payload.color_model(),
            Some(ktx2::ColorModel::ETC1S | ktx2::ColorModel::UASTC)
        ),
        "{path}: KHR_texture_basisu requires ETC1S or UASTC, got DFD {:?}, vkFormat {:?}",
        payload.color_model(),
        payload.header().format
    );
    assert_eq!(payload.header().format, None, "Basis payload vkFormat");
}

#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p0_3_entity_lump_preserves_m_connections_io() {
    let path = "maps/backgrounds/hero_frontpage_grimstroke/entities/default_ents.vents_c";
    let bytes = install().read("dota/maps/backgrounds/hero_frontpage_grimstroke.vpk", path);
    let resource = required(Resource::parse(&bytes), path);
    let raw = data(&resource, path);
    let authored: Vec<_> = rows(&raw, "m_entityKeyValues")
        .iter()
        .filter(|entity| {
            entity
                .get("keyValues3Data")
                .and_then(|kv| kv.get("values"))
                .is_some()
        })
        .map(|entity| rows(entity, "m_connections"))
        .collect();
    assert_eq!(
        authored.iter().map(|row| row.len()).sum::<usize>(),
        6,
        "{path}: fixture I/O count"
    );

    let typed = required(EntityLump::read(&resource), path);
    let imported: Vec<_> = typed
        .entities
        .iter()
        .map(|entity| rows(entity, "m_connections"))
        .collect();
    assert_eq!(imported.len(), authored.len(), "{path}: entity count");
    assert!(
        imported == authored,
        "{path}: EntityLump exposes {} of the 6 authored m_connections I/O records on its entities",
        imported.iter().map(|row| row.len()).sum::<usize>()
    );
}

// Fixture: LOTUS_SOUND.
#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p0_4_loop_start_and_end_preserved_in_sound_and_wav_smpl() {
    let bytes = install().read(DOTA, LOTUS_SOUND);
    let resource = required(Resource::parse(&bytes), LOTUS_SOUND);
    let ctrl = kv3(&resource, b"CTRL");
    let authored = ctrl.get("m_vSound").expect("lotus CTRL.m_vSound");
    let loop_point = |field| {
        let point = authored.get(field).and_then(Value::as_u64).expect(field);
        u32::try_from(point).expect("loop sample fits a RIFF smpl record")
    };
    let points = (loop_point("m_nLoopStart"), loop_point("m_nLoopEnd"));
    assert_eq!(points, (63_654, 193_577), "lotus authored loop points");
    let sound = required(Sound::parse(&bytes, &mut Budget::default()), LOTUS_SOUND);
    assert_eq!(sound.format(), SoundFormat::Wav);
    assert!(sound.looping());
    // Source's loop ends on the last sample, which is inclusive in RIFF smpl.
    assert_eq!(sound.samples(), u64::from(points.1) + 1);
    assert_eq!(
        wav_sample_loop(&sound.file()),
        Some(points),
        "{LOTUS_SOUND}: WAV smpl must preserve CTRL.m_vSound's inclusive loop sample positions"
    );
}

#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p0_4_lipsync_handles_m_fltime_m_flvalue() {
    let path = "sounds/vo/tidehunter/tide_arc_respawn_05.vsnd_c";
    let bytes = install().read(DOTA, path);
    let resource = required(Resource::parse(&bytes), path);
    let ctrl = kv3(&resource, b"CTRL");
    let voice = ctrl.get("m_vSound").expect("tide CTRL.m_vSound");
    let sentence = rows(voice, "m_Sentences").first().expect("tide sentence");
    let authored: Vec<_> = rows(sentence, "m_EmphasisSamples")
        .iter()
        .map(|row| {
            let field = |key| row.get(key).and_then(Value::finite_f32).expect(key);
            (field("m_flTime"), field("m_flValue"))
        })
        .collect();
    assert_eq!(authored.len(), 4, "{path}: fixture emphasis count");
    let lipsync = required(Lipsync::parse(&bytes, &mut Budget::default()), path);
    assert_eq!(
        lipsync.emphasis, authored,
        "{path}: authored emphasis points"
    );
}

fn assert_dynamic_material(
    path: &str,
    table: &str,
    extra: &str,
    names: &[&str],
    project: impl FnOnce(&str, &Value) -> Json,
) {
    let bytes = install().read(DOTA, path);
    let resource = required(Resource::parse(&bytes), path);
    let source = required(
        Source2Material::read(&resource, &mut Budget::default()),
        path,
    );
    let authored = rows(source.data(), table);
    assert_eq!(
        authored
            .iter()
            .map(|row| string(row, "m_name").expect("dynamic parameter name"))
            .collect::<Vec<_>>(),
        names
    );
    let extras = project(
        path.strip_suffix("_c").expect("compiled VMAT path"),
        source.data(),
    );
    let preserved = &extras[extra];
    assert_eq!(
        preserved.as_object().map(serde_json::Map::len),
        Some(authored.len()),
        "{path}: extras.vmat.{extra} must retain each of the {} authored {table} expressions",
        authored.len()
    );
    for row in authored {
        let name = string(row, "m_name").expect("dynamic parameter name");
        let bytecode = row
            .get("m_value")
            .and_then(Value::as_blob)
            .expect("expression bytecode");
        assert_eq!(preserved[name], json!(bytecode), "{path}: {name} bytecode");
    }
}

// Fixture: nem_card_3.vmat_c on the nem_cards.vmdl_c model.
#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p0_5_material_preserves_dynamic_params_and_textures() {
    assert_dynamic_material(
        "maps/backgrounds/models/frontpage_nemestice/materials/nem_card_3.vmat_c",
        "m_dynamicParams",
        "DynamicParams",
        &[
            "g_flBloomScale",
            "g_flOverbrightFactor",
            "g_vDetailTexCoordOffset",
        ],
        |material, _| {
            let model = "maps/backgrounds/models/frontpage_nemestice/nem_cards.vmdl_c";
            let exported = install().export(model, &ModelOptions::new(&png_uri));
            let document = glb_json(&exported.glb);
            document["materials"]
                .as_array()
                .expect("nem_cards GLB materials")
                .iter()
                .map(|material| &material["extras"]["vmat"])
                .find(|extras| extras["Name"] == material)
                .expect("nem_card_3 GLB material extras")
                .clone()
        },
    );
}

#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p0_5_material_preserves_dynamic_texture_expression() {
    assert_dynamic_material(
        "dev/panorama_world_panel_additive.vmat_c",
        "m_dynamicTextureParams",
        "DynamicTextureParams",
        &["g_tColor"],
        |material, data| required(Material::from_vmat(material, data), material).extras,
    );
}

#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p0_6_kv3_text_escaped_single_quote() {
    let path = "core/tools/met/met_tooltips.kv3";
    let bytes = install().loose(path);
    let document = required(parse_text(&bytes), path);
    let tooltip = document
        .root
        .get("ToolTips")
        .and_then(|rows| string(rows, "AlphaTestReference_Tooltip"))
        .expect("alpha test tooltip");
    // A short syntactic anchor proves KV3 removed the escape and retained the quote.
    assert!(
        tooltip.contains("'alpha test'"),
        "{path}: expected unescaped quote"
    );
}

#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p0_6_kv1_ordered_reads_large_items_game_and_vcfg_backslash() {
    let path = "scripts/items/items_game.txt";
    let bytes = install().read(DOTA, path);
    assert_eq!(bytes.len(), 52_337_736, "{path}: build-6997 fixture length");
    let text = required(std::str::from_utf8(&bytes), path);
    let parsed = required(parse_ordered(text.trim_start_matches('\u{feff}')), path);
    assert!(
        parsed
            .get("items_game")
            .and_then(|tree| tree.get("items"))
            .and_then(Kv::block)
            .is_some_and(|items| !items.is_empty()),
        "{path}: ordered items_game.items block"
    );
}

#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p0_6_vcfg_backslash_binding_is_a_literal_key() {
    let path = "dota/cfg/user_keys_default.vcfg";
    let bytes = install().loose(path);
    let text = required(std::str::from_utf8(&bytes), path);
    let parsed = required(parse_ordered(text), path);
    let bindings = parsed
        .get("config")
        .and_then(|cfg| cfg.get("bindings"))
        .expect("config.bindings");
    assert_eq!(
        bindings.get("\\").and_then(Kv::as_str),
        Some("toggleconsole"),
        "{path}: literal backslash key"
    );
}

#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p0_7_addon_soundevent_non_scalar_volume_and_basket_placeholder_clip() {
    let path = "dota_addons/last_hit_trainer/soundevents/game_sounds_last_hit_trainer.vsndevts_c";
    let bytes = install().loose(path);
    let resource = required(Resource::parse(&bytes), path);
    let mut graph = SoundEventGraph::default();
    required(graph.read_events(&resource, &mut Budget::default()), path);
    let raw = graph
        .event_definition("RoundStart")
        .expect("RoundStart definition");
    // This build stores a numeric string, even though the typed reader rejects it as nonnumeric.
    assert_eq!(
        string(raw, "volume").and_then(|value| value.parse::<f32>().ok()),
        Some(0.9)
    );
    let events = required(read_sound_events(&resource, &mut Budget::default()), path);
    let event = events
        .iter()
        .find(|event| event.name == "RoundStart")
        .expect("typed RoundStart event");
    assert_eq!(
        event.volume,
        Some(0.9),
        "{path}: RoundStart numeric string volume"
    );
}

#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p0_7_basket_zero_frame_placeholder_decodes_without_samples() {
    let path = "models/heroes/snapfire/debut/assets/basket/basket.vmdl_c";
    let bytes = install().read(DOTA, path);
    let resource = required(Resource::parse(&bytes), path);
    let set = required(AnimationSet::read(&resource), path);
    let index = set
        .clips
        .iter()
        .position(|clip| clip.name == "hammer_placeholder")
        .expect("hammer_placeholder in basket");
    assert_eq!(
        set.clips[index].frames, 0,
        "{path}: authored placeholder frame count"
    );
    let tracks = required(
        set.decode_clip(index),
        format_args!("{path}::hammer_placeholder must decode an empty [0, -1] frame range"),
    );
    assert!(
        tracks
            .bones
            .iter()
            .all(|track| track.rotation.times.is_empty()
                && track.translation.times.is_empty()
                && track.scale.times.is_empty()),
        "{path}: zero-frame placeholder emitted bone keys"
    );
    assert!(
        tracks.morphs.is_empty() && tracks.movements.is_empty(),
        "{path}: zero-frame placeholder emitted morph or movement samples"
    );
}

// Wave 2. Asset resolution and source data.

const ERROR_MODEL: &str = "maps/error/worldnode000_mesh_base.vmdl_c";
const ERROR_MESH: &str = "maps/error/worldnode000_mesh_base.vmesh_c";

// Fixture: ERROR_PACKAGE, ERROR_MODEL and ERROR_MESH.
#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p1_standalone_vmesh_and_ref_meshes_models() {
    let dota = install();
    let map = dota.open_package(ERROR_PACKAGE);
    let bytes = dota.read(ERROR_PACKAGE, ERROR_MODEL);
    let resource = required(Resource::parse(&bytes), ERROR_MODEL);
    let model = data(&resource, ERROR_MODEL);
    let refs: Vec<_> = rows(&model, "m_refMeshes")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(
        refs,
        [ERROR_MESH.strip_suffix("_c").expect("compiled mesh path")]
    );

    let exported = required(
        export_model(
            &dota.source,
            &[&map, dota.main(), dota.core()],
            ERROR_MODEL,
            &ModelOptions::new(&png_uri),
        ),
        format_args!(
            "{ERROR_MODEL}: default export must resolve its externally referenced {ERROR_MESH}"
        ),
    );
    let document = glb_json(&exported.glb);
    assert_gltf_mesh_primitives(&document);
    let index_counts: Vec<_> = document["meshes"]
        .as_array()
        .expect("external render meshes")
        .iter()
        .flat_map(|mesh| mesh["primitives"].as_array().expect("render primitives"))
        .map(|primitive| {
            let index = primitive["indices"].as_u64().expect("draw index accessor") as usize;
            document["accessors"][index]["count"]
                .as_u64()
                .expect("draw index count")
        })
        .collect();
    assert_eq!(
        index_counts,
        [36, 7740],
        "{ERROR_MESH}: both referenced draws and their indices"
    );
}

// Fixture: ERROR_PACKAGE and ERROR_MESH.
#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p1_standalone_vmesh_ntro_preserves_inline_vertex_and_index_streams() {
    let bytes = install().read(ERROR_PACKAGE, ERROR_MESH);
    let resource = required(Resource::parse(&bytes), ERROR_MESH);
    let mesh = data(&resource, ERROR_MESH);
    for (table, expected) in [
        ("m_vertexBuffers", [(24, 20), (3929, 24)]),
        ("m_indexBuffers", [(36, 2), (7740, 2)]),
    ] {
        let buffers = rows(&mesh, table);
        assert_eq!(buffers.len(), expected.len(), "{ERROR_MESH}: {table} count");
        for (buffer, (elements, stride)) in buffers.iter().zip(expected) {
            assert_eq!(
                buffer.get("m_nElementCount").and_then(Value::as_usize),
                Some(elements),
                "{table}: elements"
            );
            assert_eq!(
                buffer
                    .get("m_nElementSizeInBytes")
                    .and_then(Value::as_usize),
                Some(stride),
                "{table}: stride"
            );
            assert_eq!(
                buffer
                    .get("m_pData")
                    .and_then(Value::as_blob)
                    .map(<[u8]>::len),
                Some(elements * stride),
                "{table}: inline stream length"
            );
        }
    }
}

// Wave 3. Scene, entity and collision semantics.

fn assert_binary_entities(package: &str, path: &str, count: usize) {
    let bytes = install().read(package, path);
    let resource = required(Resource::parse(&bytes), path);
    let raw = data(&resource, path);
    let entities = rows(&raw, "m_entityKeyValues");
    assert_eq!(entities.len(), count, "{path}: authored entity count");
    assert!(
        entities.iter().all(|entity| entity
            .get("m_keyValuesData")
            .and_then(Value::as_blob)
            .and_then(|blob| blob.get(..4))
            == Some(&1u32.to_le_bytes())),
        "{path}: expected binary-v1 records"
    );
    let lump = required(
        EntityLump::read(&resource),
        format_args!("{path}: decode {count} binary-v1 entity keyvalue records"),
    );
    assert_eq!(lump.entities.len(), count, "{path}: decoded entity count");
    assert!(
        lump.entities
            .iter()
            .all(|entity| string(entity, "classname").is_some_and(|class| !class.is_empty())),
        "{path}: decoded classname for each entity"
    );
}

// Fixture: ANNIVERSARY_PACKAGE and ANNIVERSARY_ENTITIES.
#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p1_binary_entity_lumps_and_world_descriptors() {
    assert_binary_entities(ANNIVERSARY_PACKAGE, ANNIVERSARY_ENTITIES, 7);
}

// Fixture: ERROR_PACKAGE and ERROR_ENTITIES.
#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p1_error_map_decodes_binary_entity_keyvalues() {
    assert_binary_entities(ERROR_PACKAGE, ERROR_ENTITIES, 1);
}

fn assert_world_descriptors(package: &str, world: &str, lump: &str) {
    let dota = install();
    let map = dota.open_package(package);
    let bytes = dota.read(package, world);
    let resource = required(Resource::parse(&bytes), world);
    let world_data = data(&resource, world);
    let dependency = lump.strip_suffix("_c").expect("compiled entity lump path");
    assert!(
        rows(&world_data, "m_entityLumps")
            .iter()
            .any(|value| value.as_str() == Some(dependency))
    );
    let descriptors = required(
        WorldDescriptors::read(&dota.source, &[&map, dota.main(), dota.core()], world),
        format_args!("{world}: descriptors must follow {lump}"),
    );
    let authored_nodes = rows(&world_data, "m_worldNodes");
    assert!(
        !authored_nodes.is_empty(),
        "{world}: expected world node references"
    );
    assert_eq!(
        descriptors.geometry.nodes.len(),
        authored_nodes.len(),
        "{world}: resolved world nodes"
    );
}

// Fixture: ANNIVERSARY_PACKAGE, ANNIVERSARY_ENTITIES and its world.vwrld_c.
#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p1_anniversary_world_descriptors_follow_binary_entity_lump() {
    assert_world_descriptors(
        ANNIVERSARY_PACKAGE,
        "maps/backgrounds/dashboard_background_10th_anniversary/world.vwrld_c",
        ANNIVERSARY_ENTITIES,
    );
}

// Fixture: ERROR_PACKAGE, ERROR_ENTITIES and its world.vwrld_c.
#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p1_error_world_descriptors_follow_binary_entity_lump() {
    assert_world_descriptors(ERROR_PACKAGE, "maps/error/world.vwrld_c", ERROR_ENTITIES);
}

fn assert_legacy_collision_mesh(package: &str, path: &str, counts: &[usize]) {
    let bytes = install().read(package, path);
    let resource = required(Resource::parse(&bytes), path);
    let source = data(&resource, path);
    let authored: Vec<_> = shapes(&source, "m_meshes")
        .map(|mesh| rows(mesh.get("m_Mesh").expect("collision mesh"), "m_Triangles"))
        .collect();
    let actual_counts: Vec<_> = authored.iter().map(|triangles| triangles.len()).collect();
    assert_eq!(
        actual_counts, counts,
        "{path}: authored triangle object counts"
    );
    let physics = required(
        Physics::from_document_root(&source, &mut Budget::default()),
        format_args!("{path}: import legacy vphys collision meshes"),
    );
    assert_eq!(
        physics.meshes.len(),
        counts.len(),
        "{path}: retained every collision mesh"
    );
    for (index, (mesh, triangles)) in physics.meshes.iter().zip(authored).enumerate() {
        assert_eq!(
            mesh.triangles.len(),
            triangles.len(),
            "{path}: mesh {index} triangle count"
        );
        for (triangle, wire) in mesh.triangles.iter().zip(triangles) {
            let indices: &[Value; 3] = rows(wire, "m_nIndex")
                .try_into()
                .expect("three triangle indices");
            let expected: [u32; 3] = std::array::from_fn(|axis| {
                let index = indices[axis]
                    .as_u64()
                    .expect("authored collision vertex index");
                u32::try_from(index).expect("index fits in u32")
            });
            assert_eq!(*triangle, expected, "{path}: legacy m_nIndex triple");
        }
    }
}

fn shapes<'a>(root: &'a Value, key: &'a str) -> impl Iterator<Item = &'a Value> {
    rows(root, "m_parts")
        .iter()
        .filter_map(|part| part.get("m_rnShape"))
        .flat_map(move |shape| rows(shape, key))
}

#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p1_physics_spheres_capsules_and_legacy_triangles() {
    assert_legacy_collision_mesh(
        "dota/maps/creeptests.vpk",
        "maps/creeptests/world_physics.vphys_c",
        &[137_200, 265],
    );
}

#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p1_physics_blackmap_imports_legacy_triangle_arrays() {
    assert_legacy_collision_mesh(
        "dota/maps/blackmap.vpk",
        "maps/blackmap/world_physics.vphys_c",
        &[12],
    );
}

fn assert_collision_shape_import(path: &str, list: &str, geometry: &str, radius: f32) {
    let bytes = install().read(DOTA, path);
    let resource = required(Resource::parse(&bytes), path);
    let source = kv3(&resource, b"PHYS");
    let authored: Vec<_> = shapes(&source, list).collect();
    assert_eq!(authored.len(), 1, "{path}: one authored {geometry} record");
    assert_eq!(
        authored[0]
            .get(geometry)
            .and_then(|shape| shape.get("m_flRadius"))
            .and_then(Value::finite_f32),
        Some(radius),
        "{path}: authored {geometry} radius"
    );
    let physics = required(Physics::read(&resource, &mut Budget::default()), path);
    assert_eq!(
        physics.unread, 0,
        "{path}: typed physics must import the authored {geometry} geometry, including radius {radius}"
    );
}

#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p1_physics_imports_sphere_collision_geometry() {
    assert_collision_shape_import(
        "models/events/dark_carnival/crate_drop_minigame/crate_drop_hazard.vmdl_c",
        "m_spheres",
        "m_Sphere",
        25.0,
    );
}

#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p1_physics_imports_capsule_collision_geometry() {
    assert_collision_shape_import(
        "models/events/dark_carnival/crate_drop_minigame/crate_drop_big_bomb.vmdl_c",
        "m_capsules",
        "m_Capsule",
        30.0,
    );
}

// The public Resource API can inspect visibility and surface metadata. The
// actual PVS queries and resolved surface-property objects require new readers.

#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p1_vvis_resource_preserves_cluster_metadata_and_vxvs_spans() {
    let path = "maps/backgrounds/700_mk/world_visibility.vvis_c";
    let bytes = install().read("dota/maps/backgrounds/700_mk.vpk", path);
    let resource = required(Resource::parse(&bytes), path);
    let data = data(&resource, path);
    let size = |value: &Value, key| value.get(key).and_then(Value::as_usize).expect(key);
    assert_eq!(size(&data, "m_nBaseClusterCount"), 2);
    assert_eq!(size(&data, "m_nPVSBytesPerCluster"), 4);
    let vxvs = resource.block(b"VXVS").expect("voxel visibility block");
    for (name, width, offset, count) in [
        ("m_NodeBlock", 8, 0, 1),
        ("m_RegionBlock", 8, 8, 1),
        ("m_EnclosedClusterListBlock", 8, 16, 0),
        ("m_EnclosedClustersBlock", 2, 16, 0),
        ("m_MasksBlock", 8, 16, 1),
        ("m_nVisBlocks", 1, 24, 8),
    ] {
        let span = data.get(name).expect(name);
        assert_eq!(size(span, "m_nOffset"), offset, "{path}: {name} offset");
        assert_eq!(size(span, "m_nElementCount"), count, "{path}: {name} count");
        assert!(
            offset + count * width <= vxvs.len(),
            "{path}: {name} fits VXVS block"
        );
    }
}

#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p1_vsurf_resource_preserves_surface_names_and_parent_hashes() {
    let path = "surfaceproperties/surfaceproperties.vsurf_c";
    let bytes = install().read(CORE, path);
    let resource = required(Resource::parse(&bytes), path);
    let data = data(&resource, path);
    let surfaces = rows(&data, "SurfacePropertiesList");
    assert_eq!(surfaces.len(), 81, "{path}: authored surface count");
    let find = |name| {
        surfaces
            .iter()
            .find(|row| string(row, "surfacePropertyName") == Some(name))
            .expect(name)
    };
    let base = find("solidmetal");
    let child = find("Metal_Box");
    assert_eq!(string(child, "base"), Some("solidmetal"));
    assert_eq!(
        base.get("m_nameHash").and_then(Value::as_u64),
        Some(2_843_522_288)
    );
    assert_eq!(child.get("m_baseNameHash"), base.get("m_nameHash"));
    assert_eq!(
        base.get("physics")
            .and_then(|value| value.get("density"))
            .and_then(Value::as_f64),
        Some(2700.0)
    );
}

// Wave 2. Manifest and model dependencies share the need for a typed reader.

#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p1_vvis_vsurf_vdata_vrman_typed_import() {
    let path = "soundevents/soundevents_manifest.vrman_c";
    let bytes = install().read(DOTA, path);
    let resource = required(Resource::parse(&bytes), path);
    let references = required(resource.external_refs(), path);
    assert_eq!(references.len(), 492, "{path}: dependencies in RERL");
    let data = required(
        resource.data().unwrap_or_else(|| panic!("{path}: Resource::data leaves the grouped version-1 manifest as raw DATA; expected a decoded resource list")),
        path,
    );
    let groups = rows(&data, "resourceManifest");
    assert_eq!(
        groups
            .iter()
            .map(|group| group.slice().len())
            .collect::<Vec<_>>(),
        [1, 1, 490],
        "{path}: authored manifest group sizes"
    );
    assert_eq!(
        groups[0].slice()[0].as_str(),
        Some("soundstacks/soundstacks_manifest.vrman")
    );
    assert_eq!(
        groups[1].slice()[0].as_str(),
        Some("soundevents/soundevents_manifest_core.vrman")
    );
}

// Wave 4. Audio, animation, particles, and Panorama.

#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p1_vtex_native_preserves_all_three_brdf_lut_array_layers() {
    let path = "textures/dev/brdf_lut.vtex_c";
    let bytes = install().read(CORE, path);
    let resource = required(Resource::parse(&bytes), path);
    let texture = required(VTex::parse(&bytes), path);
    let meta = texture.meta();
    assert!(meta.flags.is_array(), "{path}: authored texture array flag");
    assert_eq!(meta.format, VTexFormat::Rgba16161616f);
    assert_eq!(meta.mip_count, 1);
    let mip = texture.mip(0).expect("authored array mip");
    assert_eq!(mip.dimensions(), [64, 64, 3]);
    let layer_size = 64 * 64 * 8;
    assert_eq!(resource.trailing().len(), 3 * layer_size);
    assert_eq!(mip.data().len(), 3 * layer_size);
    for (layer, authored) in resource.trailing().chunks_exact(layer_size).enumerate() {
        assert!(
            mip.image(layer as u32, 0) == Some(authored),
            "{path}: layer {layer} differs from stored RGBA16F bytes"
        );
    }
    assert!(
        mip.image(0, 0) != mip.image(1, 0),
        "{path}: distinct layers"
    );
    assert!(mip.image(3, 0).is_none() && texture.mip(1).is_none());
}

#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p1_particle_snapshots_color_and_over_8_attrs() {
    let path = "models/heroes/muerta/debut/models/fx/muerta_debut_bg_debris_swirl_01_fx.vsnap_c";
    let bytes = install().read(DOTA, path);
    let resource = required(Resource::parse(&bytes), path);
    let snapshot = data(&resource, path);
    let color = rows(&snapshot, "attributes")
        .iter()
        .find(|row| string(row, "name") == Some("color"))
        .expect("authored color attribute");
    assert_eq!(string(color, "type"), Some("float3"));
    assert_eq!(
        color.get("data_size").and_then(Value::as_usize),
        Some(57 * 12)
    );

    let typed = required(Snapshot::read(&resource), path);
    assert!(
        !matches!(typed, Snapshot::Unsupported(_)),
        "{path}: typed snapshot rejects a 57-point snapshot with a color:float3 stream: {typed:?}"
    );
    if let Snapshot::Points { positions, .. } = typed {
        assert_eq!(positions.len(), 57, "{path}: imported particle count");
    }
}

#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p1_snapshot_accepts_ten_authored_attribute_streams() {
    let path = "particles/models/heroes/muerta/muerta_ult/muerta_leg_l_fx.vsnap_c";
    let bytes = install().read(DOTA, path);
    let resource = required(Resource::parse(&bytes), path);
    let snapshot = data(&resource, path);
    assert_eq!(rows(&snapshot, "attributes").len(), 10);
    assert_eq!(
        snapshot.get("num_particles").and_then(Value::as_usize),
        Some(4)
    );

    let typed = required(
        Snapshot::read(&resource),
        format_args!("{path}: import all ten authored attribute streams"),
    );
    assert!(
        !matches!(typed, Snapshot::Unsupported(_)),
        "{path}: ten-stream snapshot must expose the authored particles: {typed:?}"
    );
}

fn assert_voice_container(package: &str, path: &str, class: &str) {
    let bytes = install().read(package, path);
    let resource = required(Resource::parse(&bytes), path);
    let ctrl = kv3(&resource, b"CTRL");
    assert_eq!(
        string(&ctrl, "_class"),
        Some(class),
        "{path}: authored voice container class"
    );
    assert!(
        resource.trailing().is_empty(),
        "{path}: graph fixture has no PCM stream"
    );
    let sound = required(
        Sound::parse(&bytes, &mut Budget::default()),
        format_args!("{path}: sound import must recognize the authored {class} graph"),
    );
    assert_eq!(
        sound.samples(),
        0,
        "{path}: procedural container has no authored PCM samples"
    );
}

#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p1_voice_container_vsnd_graphs() {
    assert_voice_container(
        DOTA,
        "sounds/graphs/__main__.vsnd_c",
        "CVoiceContainerVMixSnd",
    );
}

#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p1_voice_container_switch_imports_without_pcm_channels() {
    assert_voice_container(
        CORE,
        "sounds/containers/random_switch.vsnd_c",
        "CVoiceContainerSwitch",
    );
}

#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p1_panorama_source_maps_ref_kinds_and_js_svg_assets() {
    let path = "panorama/hud_skins/aghanims_labyrinth_2021/hud_skin_fx.vcss_c";
    let bytes = install().read(DOTA, path);
    let resource = required(Resource::parse(&bytes), path);
    let map = kv3(&resource, b"SrMa");
    assert_eq!(
        rows(&map, "DBITSLC").len(),
        946,
        "{path}: source map entry count"
    );
    let blocks_without_map: Vec<_> = resource
        .blocks()
        .iter()
        .filter(|block| block.kind != *b"SrMa")
        .map(|block| (&block.kind, required(resource.bytes(block), path).to_vec()))
        .collect();
    let mut without_map = wire::resource(&blocks_without_map);
    without_map[6..8].copy_from_slice(&resource.version().to_le_bytes());
    let style_with_map = required(read_style(&bytes), path);
    let style_without_map = required(read_style(&without_map), path);
    assert!(
        style_with_map != style_without_map,
        "{path}: typed styles are identical with and without their SrMa source map (946 location records)"
    );
}

fn replace_reference_kind(
    node: &Value,
    reference: &str,
    depth: usize,
    changed: &mut usize,
) -> Value {
    assert!(depth < 128, "fixture Panorama AST depth");
    if let Some(fields) = node.as_object() {
        let target = string(node, "eType") == Some("REFERENCE_PASSTHROUGH")
            && string(node, "name") == Some(reference);
        *changed += usize::from(target);
        return Value::object(fields.iter().map(|(key, value)| {
            if target && key == "eType" {
                (key, Value::string("REFERENCE_COMPILED"))
            } else {
                (
                    key,
                    replace_reference_kind(value, reference, depth + 1, changed),
                )
            }
        }));
    }
    if let Some(array) = node.as_array() {
        return Value::from_array(
            array
                .iter()
                .map(|value| replace_reference_kind(value, reference, depth + 1, changed)),
        );
    }
    node.clone()
}

#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p1_panorama_layout_preserves_compiled_vs_passthrough_ref_kind() {
    let path = "panorama/layout/dashboard_background_map_update_2023.vxml_c";
    let bytes = install().read(DOTA, path);
    let resource = required(Resource::parse(&bytes), path);
    let tree = kv3(&resource, b"LaCo");
    let reference = "{resources}/videos/events/map_update_2023/map_update_2023_embiggening.webm";
    let mut changes = 0;
    let alternate_tree = replace_reference_kind(&tree, reference, 0, &mut changes);
    assert_eq!(
        changes, 1,
        "{path}: expected one authored REFERENCE_PASSTHROUGH"
    );
    let real = required(layout_from_kv3(&tree, &mut Budget::default()), path);
    let alternate = required(
        layout_from_kv3(&alternate_tree, &mut Budget::default()),
        path,
    );
    // ValveResourceFormat emits file:// for passthrough and s2r:// for compiled references.
    assert!(
        real != alternate,
        "{path}: layout drops the difference between REFERENCE_PASSTHROUGH and REFERENCE_COMPILED for {reference}"
    );
}

#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p1_panorama_vjs_version_four_preserves_plaintext_payload() {
    let path = "panorama/scripts/custom_ui_container_gameinfo.vjs_c";
    let bytes = install().read(DOTA, path);
    let resource = required(Resource::parse(&bytes), path);
    assert_eq!(resource.version(), 4, "{path}: plaintext script version");
    let source = required(
        std::str::from_utf8(resource.block(b"DATA").expect("script payload")),
        path,
    );
    assert!(source.starts_with("function ToggleInfo()") && source.contains("gameinfo_visible"));
}

#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p1_panorama_vsvg_envelope_preserves_the_xml_payload_and_crc() {
    let path = "panorama/images/compendium/international2024/crown.vsvg_c";
    let bytes = install().read(DOTA, path);
    let resource = required(Resource::parse(&bytes), path);
    assert_eq!(resource.version(), 2);
    let data = resource.block(b"DATA").expect("SVG payload and header");
    let crc = u32::from_le_bytes(data[..4].try_into().expect("SVG CRC"));
    assert_eq!(&data[4..6], &[0, 0], "{path}: no image table");
    let svg = required(std::str::from_utf8(&data[6..]), path);
    assert!(svg.starts_with("<svg ") && svg.trim_end().ends_with("</svg>"));
    assert_eq!(
        crc32fast::hash(svg.as_bytes()),
        crc,
        "{path}: SVG payload checksum"
    );
}

// Wave 5. A representative typed VData payload and its file/line/column records.

#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p1_vdata_preserves_value_types_and_flci_locations() {
    let path = "scripts/battle_report_hero_stat_list.vdata_c";
    let bytes = install().read(DOTA, path);
    let resource = required(Resource::parse(&bytes), path);
    let data = data(&resource, path);
    assert_eq!(
        string(&data, "generic_data_type"),
        Some("CDOTABattleReportHeroTrackedStatList")
    );
    let kez = data.get("kez").expect("Kez typed VData row");
    let fields = rows(kez, "m_vecTrackedStatNames");
    assert_eq!(fields.len(), 5);
    assert_eq!(fields[0].as_str(), Some("kez_echo_slash_damage"));
    assert!(
        fields
            .iter()
            .all(|name| name.as_str().is_some_and(|name| name.starts_with("kez_")))
    );
    let locations = kv3(&resource, b"FLCI");
    assert_eq!(
        locations.get("flc_count").and_then(Value::as_usize),
        Some(133)
    );
    for name in ["flc_file_ids", "flc_lines", "flc_columns"] {
        assert_eq!(
            rows(&locations, name).len(),
            133,
            "{path}: {name} location entries"
        );
    }
}

const GYRO: &str = "models/heroes/gyro/gyro.vmdl_c";
const LION: &str = "models/heroes/lion/lion.vmdl_c";

// Fixture: GYRO and its four named rotor layers. Wave 4.
#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p1_gyro_layered_additive_clips_and_morph_root_motion_export() {
    let names = [
        "rattle_loop",
        "rattle_loop_02",
        "guns_rattle_loop",
        "guns_rattle_loop02",
    ];
    let bytes = install().read(DOTA, GYRO);
    let resource = required(Resource::parse(&bytes), GYRO);
    let set = required(AnimationSet::read(&resource), GYRO);
    assert!(names.iter().all(|name| {
        set.sequences
            .iter()
            .any(|seq| seq.name == *name && seq.flags.delta)
    }));
    let export = install().export(
        GYRO,
        &ModelOptions {
            skeleton: true,
            anims: &names,
            ..ModelOptions::new(&png_uri)
        },
    );
    let document = glb_json(&export.glb);
    let written: Vec<_> = document["animations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|clip| clip["name"].as_str())
        .collect();
    assert_eq!(
        written, names,
        "{GYRO}: requested authored additive rotor layers disappeared at the GLB boundary"
    );
}

// Fixture: LION and loadout_spawn. Wave 4.
#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p1_glb_exports_authored_anim_morph_tracks() {
    let name = "loadout_spawn";
    let bytes = install().read(DOTA, LION);
    let resource = required(Resource::parse(&bytes), LION);
    let set = required(AnimationSet::read(&resource), LION);
    let index = set
        .clips
        .iter()
        .position(|clip| clip.name == name)
        .expect("Lion loadout_spawn clip");
    let tracks = required(set.decode_clip(index), LION);
    assert!(
        tracks.morphs.iter().any(|track| track
            .keys
            .values
            .windows(2)
            .any(|pair| pair[0] != pair[1])),
        "{LION}::{name}: authored animated morph-controller samples"
    );
    let export = install().export(
        LION,
        &ModelOptions {
            skeleton: true,
            anims: &[name],
            ..ModelOptions::new(&png_uri)
        },
    );
    let document = glb_json(&export.glb);
    let animation = document["animations"]
        .as_array()
        .expect("Lion GLB animations")
        .iter()
        .find(|clip| clip["name"] == name)
        .expect("Lion GLB loadout_spawn");
    let channels = animation["channels"]
        .as_array()
        .expect("animation channels");
    assert!(
        channels
            .iter()
            .any(|channel| channel["target"]["path"] == "weights"),
        "{LION}::{name}: GLB needs an animated weights channel for its {} authored morph tracks",
        tracks.morphs.len()
    );
}

fn glb_translation_samples(
    glb: &[u8],
    document: &Json,
    animation: &Json,
    node: u64,
) -> Vec<[f32; 3]> {
    let index = |value: &Json| value.as_u64().expect("glTF nonnegative index") as usize;
    let channel = animation["channels"]
        .as_array()
        .expect("animation channels")
        .iter()
        .find(|channel| {
            channel["target"]["node"] == node && channel["target"]["path"] == "translation"
        })
        .expect("root node translation channel");
    let sampler = &animation["samplers"][index(&channel["sampler"])];
    let accessor = &document["accessors"][index(&sampler["output"])];
    let view = &document["bufferViews"][index(&accessor["bufferView"])];
    assert_eq!(accessor["type"], "VEC3");
    assert_eq!(accessor["componentType"], 5126);
    assert_eq!(view["buffer"], 0, "root samples are in the GLB buffer");
    let offset = |value: &Json| value.as_u64().unwrap_or(0) as usize;
    let json_size = u32::from_le_bytes(glb[12..16].try_into().expect("GLB JSON size")) as usize;
    let binary_header = json_size + 20;
    let header = glb
        .get(binary_header..binary_header + 8)
        .expect("GLB binary chunk header");
    assert_eq!(&header[4..8], b"BIN\0");
    let bin_length = u32::from_le_bytes(header[..4].try_into().expect("BIN size")) as usize;
    let bin = glb
        .get(binary_header + 8..binary_header + 8 + bin_length)
        .expect("GLB binary chunk");
    let start = offset(&view["byteOffset"]);
    let data = bin
        .get(start..start + index(&view["byteLength"]))
        .expect("translation bufferView");
    let stride = view["byteStride"].as_u64().unwrap_or(12) as usize;
    assert!(stride >= 12, "VEC3 float stride");
    (0..index(&accessor["count"]))
        .map(|sample| {
            let start = offset(&accessor["byteOffset"]) + sample * stride;
            let chunk = data
                .get(start..start + 12)
                .expect("VEC3 translation sample");
            std::array::from_fn(|axis| {
                f32::from_le_bytes(
                    chunk[axis * 4..(axis + 1) * 4]
                        .try_into()
                        .expect("float component"),
                )
            })
        })
        .collect()
}

// Fixture: LION and run. Wave 4.
#[test]
#[ignore = "requires local Dota 2 install (HEATEL_DOTA_PATH)"]
fn dota_p1_glb_preserves_authored_root_movement_in_translation_channel() {
    let name = "run";
    let bytes = install().read(DOTA, LION);
    let resource = required(Resource::parse(&bytes), LION);
    let set = required(AnimationSet::read(&resource), LION);
    let index = set
        .clips
        .iter()
        .position(|clip| clip.name == name)
        .expect("Lion run clip");
    let tracks = required(set.decode_clip(index), LION);
    let movement = tracks
        .movements
        .last()
        .expect("Lion run has authored root motion");
    assert_eq!(
        movement.position,
        [300.0, 0.0, 0.0],
        "{LION}::{name}: Source-space movement in inches"
    );

    let export = install().export(
        LION,
        &ModelOptions {
            skeleton: true,
            anims: &[name],
            ..ModelOptions::new(&png_uri)
        },
    );
    let document = glb_json(&export.glb);
    let animation = document["animations"]
        .as_array()
        .expect("Lion GLB animations")
        .iter()
        .find(|clip| clip["name"] == name)
        .expect("Lion GLB run");
    let root_name = &set.bones().first().expect("Lion root bone").name;
    let root = document["nodes"]
        .as_array()
        .expect("GLB nodes")
        .iter()
        .position(|node| node["name"] == root_name.as_str())
        .expect("exported skeleton root");
    let samples = glb_translation_samples(&export.glb, &document, animation, root as u64);
    let first = samples.first().expect("first root translation");
    let last = samples.last().expect("final root translation");
    let expected = [0.0, 0.0, 7.62]; // Source XY Z-up, in inches, becomes glTF Y-up (y, z, x) in metres.
    let difference: [f32; 3] = std::array::from_fn(|axis| last[axis] - first[axis]);
    assert!(
        difference
            .iter()
            .zip(expected)
            .all(|(actual, expected)| (actual - expected).abs() < 1e-3),
        "{LION}::{name}: authored 300-inch root travel is {expected:?} m in glTF, got {difference:?}"
    );
}
