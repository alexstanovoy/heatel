//! Dota 2 cosmetics (`items_game.txt`), default wearables, hero model/wearable audits, and
//! Dota-specific animation attack-sound events.

use heatel::anim::{AnimationSet, BlendDimensions, read_sequences};
use heatel::model::ModelRig;
use heatel::{DirSource, Model, Resource, Vpk};
use heatel_dota::anim::attack_sound;
use heatel_dota::find_game_dir;
use heatel_dota::items_game::{HeroItem, ModifierKind, default_wearables, read_hero_items};

const GYRO: &str = "models/heroes/gyro/gyro.vmdl_c";
const PUDGE: &str = "models/heroes/pudge/pudge.vmdl_c";
const TOWER: &str = "models/props_structures/radiant_tower002.vmdl_c";

fn install() -> (DirSource, Vpk) {
    let dota = std::env::var_os("HEATEL_DOTA_PATH").map(std::path::PathBuf::from);
    let src = DirSource::new(
        find_game_dir(dota.as_deref()).expect("Dota 2 not found; set HEATEL_DOTA_PATH"),
    );
    let pak = Vpk::open(&src, "pak01_dir.vpk").unwrap();
    (src, pak)
}

fn items(src: &DirSource, pak: &Vpk) -> Vec<HeroItem> {
    read_hero_items(&pak.read_file(src, "scripts/items/items_game.txt").unwrap()).unwrap()
}

#[test]
fn hostile_items_game_is_bounded() {
    assert!(read_hero_items(&b"\"a\" {".repeat(100)).is_err());
    assert!(
        read_hero_items(b"} } } \"x\" \"y\" { }")
            .unwrap()
            .is_empty()
    );
    assert!(read_hero_items(b"\xff\xfe").is_err());
    let item = br#""r" { "items" { "1" { "used_by_heroes" { "h" "1" } "visuals" { "asset_modifier" { "type" "sound" "asset" "a" "modifier" "b" "k" "v" } } } } }"#;
    let items = read_hero_items(item).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].modifiers[0].kind, ModifierKind::Sound);
    assert_eq!(
        items[0].modifiers[0].extra,
        [("k".to_owned(), "v".to_owned())]
    );
}

#[test]
fn default_wearables_select_the_base_forms_slots() {
    let items = br#""items_game" {
        "items" {
            "1" { "prefab" "default_item" "item_slot" "weapon" "model_player" "base.vmdl" "used_by_heroes" { "hero" "1" } }
            "2" { "prefab" "default_item" "item_slot" "weapon_persona_1" "model_player" "persona.vmdl" "used_by_heroes" { "hero" "1" } }
            "3" { "prefab" "default_item" "item_slot" "hero_base" "model_player" "body.vmdl" "used_by_heroes" { "hero" "1" } }
            "4" { "prefab" "wearable" "item_slot" "weapon" "model_player" "fancy.vmdl" "used_by_heroes" { "hero" "1" } }
            "5" { "prefab" "default_item" "item_slot" "weapon" "model_player" "other.vmdl" "used_by_heroes" { "other" "1" } }
        }
    }"#;
    let items = read_hero_items(items).unwrap();
    let models: Vec<_> = default_wearables(&items, "hero")
        .filter_map(|item| item.model.as_deref())
        .collect();
    assert_eq!(models, ["base.vmdl"]);
}

#[test]
#[ignore = "needs a local Dota 2 install"]
fn shadow_fiend_cosmetics() {
    let (src, pak) = install();
    let all = items(&src, &pak);
    assert!(all.len() > 10_000, "{}", all.len());
    let mine: Vec<_> = all
        .iter()
        .filter(|i| i.heroes == ["npc_dota_hero_nevermore"])
        .collect();
    let defaults: Vec<_> = mine.iter().filter(|i| i.is_default()).collect();
    let slots: Vec<_> = defaults
        .iter()
        .map(|i| i.slot.as_deref().unwrap())
        .collect();
    assert_eq!(
        slots,
        ["head", "shoulder", "arms", "ambient_effects", "hero_base"]
    );
    let head = defaults[0];
    assert_eq!(
        head.model.as_deref(),
        Some("models/heroes/shadow_fiend/shadow_fiend_head.vmdl")
    );
    let created = |i: &HeroItem| -> Vec<String> {
        i.modifiers
            .iter()
            .filter(|m| m.kind == ModifierKind::ParticleCreate)
            .filter_map(|m| m.modifier.clone())
            .collect()
    };
    assert_eq!(
        created(head),
        ["particles/units/heroes/hero_nevermore/shadow_fiend_ambient_eyes.vpcf"]
    );
    assert_eq!(
        created(defaults[3]),
        [
            "particles/units/heroes/hero_nevermore/nevermore_trail.vpcf",
            "particles/units/heroes/hero_nevermore/nevermore_ambient_glow.vpcf"
        ]
    );
    let replaced: Vec<&str> = mine
        .iter()
        .flat_map(|i| &i.modifiers)
        .filter(|m| m.kind == ModifierKind::Particle)
        .filter_map(|m| m.asset.as_deref())
        .collect();
    for base in [
        "nevermore_shadowraze",
        "nevermore_requiemofsouls",
        "nvm_atk_blur",
    ] {
        let path = format!("particles/units/heroes/hero_nevermore/{base}.vpcf");
        assert!(replaced.contains(&path.as_str()), "{base}");
    }
}

#[test]
#[ignore = "needs a local Dota 2 install"]
fn pudge_cosmetics() {
    let (src, pak) = install();
    let all = items(&src, &pak);
    let mine: Vec<_> = all
        .iter()
        .filter(|i| i.heroes.iter().any(|h| h == "npc_dota_hero_pudge"))
        .flat_map(|i| &i.modifiers)
        .collect();
    let replaces = |kind: ModifierKind, what: &str| {
        mine.iter()
            .any(|m| m.kind == kind && m.asset.as_deref().is_some_and(|a| a.ends_with(what)))
    };
    assert!(replaces(ModifierKind::Particle, "pudge_meathook.vpcf"));
    assert!(replaces(ModifierKind::Particle, "pudge_rot.vpcf"));
    assert!(replaces(ModifierKind::Sound, "Hero_Pudge.AttackHookExtend"));
    let cp = mine
        .iter()
        .find(|m| m.kind == ModifierKind::ParticleControlPoint)
        .unwrap();
    assert!(cp.extra.iter().any(|(k, _)| k == "control_point_number"));
}

#[test]
#[ignore = "needs a local Dota 2 install"]
fn pudge_and_tower_attack_sound_events() {
    let (src, pak) = install();
    let pudge_bytes = pak.read_file(&src, PUDGE).unwrap();
    let pudge_seqs = read_sequences(&Resource::parse(&pudge_bytes).unwrap()).unwrap();
    let pudge_attacks = pudge_seqs
        .iter()
        .flat_map(|s| &s.events)
        .filter(|e| attack_sound(e) == Some(""))
        .count();
    assert!(pudge_attacks >= 14, "{pudge_attacks}");

    let tower_bytes = pak.read_file(&src, TOWER).unwrap();
    let tower_seqs = read_sequences(&Resource::parse(&tower_bytes).unwrap()).unwrap();
    let tower_events: Vec<_> = tower_seqs.iter().flat_map(|s| &s.events).collect();
    assert_eq!(tower_events.len(), 1);
    assert_eq!(attack_sound(tower_events[0]), Some(""));
    assert_eq!(tower_events[0].frame, 12);
}

#[test]
#[ignore = "requires build-6997 Dota VPKs"]
fn gyrocopter_default_wearables_resolve_front_and_rear_rotors() {
    let (source, pak) = install();
    let bytes = pak.read_file(&source, GYRO).unwrap();
    let rig = ModelRig::read(&Resource::parse(&bytes).unwrap()).unwrap();
    let attachment = rig
        .attachments
        .iter()
        .find(|point| point.name == "attach_prop1")
        .unwrap();
    assert_eq!(attachment.influences[0].bone, Some(6));
    assert_eq!(attachment.influences[0].position, [6.0, 0.0, 0.0]);
    let items = items(&source, &pak);
    let wearables: Vec<_> = default_wearables(&items, "npc_dota_hero_gyrocopter").collect();
    assert_eq!(wearables.len(), 6);
    for (slot, path, wearable_bone, base_bone) in [
        ("misc", "models/heroes/gyro/gyro_propeller.vmdl", 3, 41),
        ("back", "models/heroes/gyro/gyro_bottles.vmdl", 11, 81),
    ] {
        let item = wearables
            .iter()
            .find(|item| item.slot.as_deref() == Some(slot))
            .unwrap();
        assert_eq!(item.model.as_deref(), Some(path));
        let bytes = pak.read_file(&source, &format!("{path}_c")).unwrap();
        let wearable = ModelRig::read(&Resource::parse(&bytes).unwrap()).unwrap();
        assert_eq!(
            wearable.bone_merge_map(&rig)[wearable_bone],
            Some(base_bone)
        );
    }
}

fn hero_models(source: &DirSource, pak: &Vpk) -> Vec<(String, String)> {
    let registry = pak.read_file(source, "scripts/npc/npc_heroes.txt").unwrap();
    let paths = heatel::keyvalues::text(&registry)
        .unwrap()
        .lines()
        .filter_map(|line| {
            line.trim()
                .strip_prefix("#base ")?
                .trim()
                .strip_prefix('"')?
                .strip_suffix('"')
        });
    let scripts: Vec<_> = paths
        .map(|path| {
            pak.read_file(source, &format!("scripts/npc/{path}"))
                .unwrap()
        })
        .collect();
    let inputs: Vec<_> = scripts.iter().map(Vec::as_slice).collect();
    heatel_dota::scripts::npc_models(&inputs)
        .unwrap()
        .into_iter()
        .filter(|(hero, _)| {
            hero.starts_with("npc_dota_hero_")
                && !matches!(
                    hero.as_str(),
                    "npc_dota_hero_base" | "npc_dota_hero_target_dummy"
                )
        })
        .map(|(hero, path)| (hero, format!("{path}_c")))
        .collect()
}

#[derive(Default)]
struct Totals {
    sequences: usize,
    clips: usize,
    attachments: usize,
    layers: usize,
    poses: usize,
    blend_modes: [usize; 4],
    morph_tracks: usize,
    wearables: usize,
    matched_wearable_bones: usize,
    unmatched_wearable_bones: usize,
}

fn audit_model(bytes: &[u8], totals: &mut Totals) -> heatel::Result<ModelRig> {
    let resource = Resource::parse(bytes)?;
    let set = AnimationSet::read(&resource)?;
    let rig = ModelRig::read(&resource)?;
    let model = Model::read(&resource)?;
    assert_eq!(rig.bones.len(), model.bones.len());
    assert!(!set.sequences.is_empty());
    totals.sequences += set.sequences.len();
    totals.clips += set.clips.len();
    totals.attachments += rig.attachments.len();
    totals.poses += set.pose_parameters.len();
    for seq in &set.sequences {
        totals.layers += seq.auto_layers.len();
        let mode = match seq.blend.dimensions {
            BlendDimensions::Single => 0,
            BlendDimensions::One => 1,
            BlendDimensions::Two => 2,
            BlendDimensions::Triangular => 3,
        };
        totals.blend_modes[mode] += 1;
        for index in seq.blend.references.iter().flatten() {
            let reference = &set.references[*index];
            assert!(
                reference.clip.is_some() || reference.sequence.is_some(),
                "{}",
                reference.name
            );
        }
        for index in seq.auto_layers.iter().filter_map(|layer| layer.reference) {
            assert!(
                set.references[index].sequence.is_some(),
                "{}",
                set.references[index].name
            );
        }
    }
    for (index, clip) in set.clips.iter().enumerate() {
        let tracks = set
            .decode_clip(index)
            .unwrap_or_else(|err| panic!("clip {}: {err}", clip.name));
        assert_eq!(tracks.bones.len(), rig.bones.len());
        totals.morph_tracks += tracks.morphs.len();
    }
    Ok(rig)
}

fn audit_wearables(
    source: &DirSource,
    pak: &Vpk,
    base: &ModelRig,
    items: &[HeroItem],
    hero: &str,
    totals: &mut Totals,
) -> heatel::Result<()> {
    for item in default_wearables(items, hero) {
        let path = format!("{}_c", item.model.as_deref().unwrap());
        let bytes = pak.read_file(source, &path)?;
        let rig = ModelRig::read(&Resource::parse(&bytes)?)?;
        let map = rig.bone_merge_map(base);
        let matched = map.iter().flatten().count();
        totals.wearables += 1;
        totals.matched_wearable_bones += matched;
        totals.unmatched_wearable_bones += map.len() - matched;
    }
    Ok(())
}

#[test]
#[ignore = "requires build-6997 Dota VPKs"]
fn every_playable_hero_model_and_clip_decodes_from_the_install() {
    let (source, pak) = install();
    let models = hero_models(&source, &pak);
    assert_eq!(models.len(), 127);
    let mut totals = Totals::default();
    let items = items(&source, &pak);
    for (hero, path) in &models {
        let bytes = pak
            .read_file(&source, path)
            .unwrap_or_else(|err| panic!("{hero} {path}: {err}"));
        let rig =
            audit_model(&bytes, &mut totals).unwrap_or_else(|err| panic!("{hero} {path}: {err}"));
        audit_wearables(&source, &pak, &rig, &items, hero, &mut totals)
            .unwrap_or_else(|err| panic!("{hero}: {err}"));
    }
    assert!(totals.wearables > 500);
}
