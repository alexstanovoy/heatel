//! Output digests for fixed Dota 2 inputs. To print the observed digests, set
//! HEATEL_PRINT_PINS=1 and run this test with --nocapture (and --ignored for the fixture suite).

use std::collections::BTreeMap;
use std::fmt::Write;
use std::fs;
use std::path::PathBuf;

use heatel::export::read_from;
use heatel::{DirSource, Vpk};
use heatel_dota::gridnav::GridNav;
use heatel_dota::items_game::{self, ModifierKind};
use heatel_dota::locate::find_game_dir;
use heatel_dota::portraits;
use heatel_dota::shops;
use heatel_dota::tooltips::{
    AbilityDefinition, AbilityTags, DamageType, DebuffImmunity, Dispel, Facet, Hero, ModifierOp,
    ModifierSource, RawAbilityStrings, RawAbilityValue, RawFacetStrings, TooltipData,
    ValueModifier,
};
use serde_json::{Value as Json, json};

#[path = "../../../src/vpk/digest.rs"]
mod digest;

const TABLE: &str = include_str!("pins.tsv");
const GROUPS: [&str; 2] = ["synthetic", "dota-6997"];

const PUDGE: &str = "models/heroes/pudge/pudge.vmdl_c";
const LION: &str = "models/heroes/lion/lion.vmdl_c";
const GYRO: &str = "models/heroes/gyro/gyro.vmdl_c";
const RUBICK: &str = "models/heroes/rubick/rubick.vmdl_c";

#[test]
fn pinned_output_revision() {
    check_output_revision(TABLE);
}

#[test]
#[should_panic(expected = "unknown pin group")]
fn pin_check_rejects_rows_in_unknown_groups() {
    let table = format!(
        "OUTPUT_REV\t{}\nother/file.bin\t{}\n",
        heatel::OUTPUT_REV,
        "a".repeat(64)
    );
    Pins::new("synthetic").check_table(&table);
}

#[test]
fn synthetic_outputs_are_bit_exact() {
    let mut pins = Pins::new("synthetic");
    for (name, produce) in [
        ("tooltips-raw.json", synthetic_tooltips as fn() -> Vec<u8>),
        ("shops.json", synthetic_shops),
        ("portraits.json", synthetic_portraits),
        ("items-game.json", synthetic_items_game),
        ("gridnav.json", synthetic_gridnav),
    ] {
        let first = produce();
        let second = produce();
        assert!(
            first == second,
            "{name}: repeated parses produced different bytes"
        );
        pins.add(name, first);
    }
    pins.check();
}

#[test]
#[ignore = "requires the Dota 2 build 6997 package tree (HEATEL_DOTA_PATH)"]
fn dota_6997_outputs_are_bit_exact() {
    let install = Install::open();
    let mut pins = Pins::new("dota-6997");
    pins.add("tooltips-raw.json", dota_tooltips_raw(&install));
    pins.add("shops.json", dota_shop_catalog(&install));
    pins.add("portraits.json", dota_portrait_framing(&install));
    pins.add("items-game.json", dota_items_game(&install));
    pins.check();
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
}

fn check_output_revision(table: &str) {
    let revision = table
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("OUTPUT_REV\t"))
        .and_then(|value| value.parse::<u32>().ok())
        .expect("OUTPUT_REV header in pins.tsv");
    assert_eq!(
        heatel::OUTPUT_REV,
        revision,
        "review the pinned outputs for this revision with HEATEL_PRINT_PINS=1 and --nocapture"
    );
}

struct Pins {
    group: &'static str,
    observed: BTreeMap<&'static str, String>,
}

impl Pins {
    fn new(group: &'static str) -> Self {
        Self {
            group,
            observed: BTreeMap::new(),
        }
    }

    fn add(&mut self, name: &'static str, bytes: Vec<u8>) {
        assert!(!bytes.is_empty(), "{name}: empty output");
        let mut hex = String::with_capacity(64);
        for byte in digest::Sha256::hash(&bytes) {
            write!(hex, "{byte:02x}").unwrap();
        }
        assert!(
            self.observed.insert(name, hex).is_none(),
            "duplicate pin {name}"
        );
    }

    fn check(self) {
        self.check_table(TABLE);
    }

    fn check_table(self, table: &str) {
        if std::env::var("HEATEL_PRINT_PINS").as_deref() == Ok("1") {
            for (name, digest) in &self.observed {
                println!("\nPIN\t{}/{name}\t{digest}", self.group);
            }
        }
        check_output_revision(table);
        let mut groups = pin_groups(table);
        let expected = groups.remove(self.group).expect("pin group has no rows");
        let mut differences = Vec::new();
        for (&name, digest) in &self.observed {
            if expected.get(name).copied() != Some(digest.as_str()) {
                differences.push(format!(
                    "{name}: expected {}, got {digest}",
                    expected.get(name).copied().unwrap_or("<missing pin>")
                ));
            }
        }
        for name in expected
            .keys()
            .filter(|name| !self.observed.contains_key(*name))
        {
            differences.push(format!("{name}: missing output"));
        }
        assert!(
            differences.is_empty(),
            "{} pins at OUTPUT_REV {}:\n{}",
            self.group,
            heatel::OUTPUT_REV,
            differences.join("\n")
        );
    }
}

fn pin_groups(table: &str) -> BTreeMap<&str, BTreeMap<&str, &str>> {
    let mut groups = BTreeMap::<_, BTreeMap<_, _>>::new();
    for line in table.lines().skip(1) {
        let (path, digest) = line.split_once('\t').expect("pin path and digest");
        let (group, name) = path.split_once('/').expect("pin group and name");
        assert!(GROUPS.contains(&group), "unknown pin group {group}");
        assert!(!name.is_empty(), "empty pin name in group {group}");
        assert!(
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
            "invalid SHA-256 for {path}"
        );
        assert!(
            groups
                .entry(group)
                .or_default()
                .insert(name, digest)
                .is_none(),
            "duplicate table pin {path}"
        );
    }
    groups
}

fn bytes(json: Json) -> Vec<u8> {
    serde_json::to_vec(&json).expect("canonical JSON")
}

fn rows<T>(items: &[T], row: impl FnMut(&T) -> Json) -> Vec<Json> {
    items.iter().map(row).collect()
}

fn vectors<const N: usize>(values: &[[f32; N]]) -> Vec<Vec<u32>> {
    values
        .iter()
        .map(|value| value.map(f32::to_bits).to_vec())
        .collect()
}

fn f64_bits(values: &[f64]) -> Vec<u64> {
    values.iter().copied().map(f64::to_bits).collect()
}

fn project_damage_type(damage: &DamageType) -> Json {
    match damage {
        DamageType::Physical => json!("physical"),
        DamageType::Magical => json!("magical"),
        DamageType::Pure => json!("pure"),
        DamageType::Composite => json!("composite"),
        DamageType::HealthRemoval => json!("health_removal"),
        DamageType::None => json!("none"),
        DamageType::Other(other) => json!(["other", other]),
    }
}

fn project_debuff_immunity(immunity: &DebuffImmunity) -> Json {
    match immunity {
        DebuffImmunity::Pierces => json!("pierces"),
        DebuffImmunity::Blocked => json!("blocked"),
        DebuffImmunity::AlliesOnly => json!("allies_only"),
        DebuffImmunity::Other(other) => json!(["other", other]),
    }
}

fn project_dispel(dispel: &Dispel) -> Json {
    match dispel {
        Dispel::Basic => json!("basic"),
        Dispel::Strong => json!("strong"),
        Dispel::None => json!("none"),
        Dispel::Other(other) => json!(["other", other]),
    }
}

fn project_tags(tags: &AbilityTags) -> Json {
    json!({
        "behavior": tags.behavior,
        "target_team": tags.target_team,
        "target_type": tags.target_type,
        "target_flags": tags.target_flags,
        "damage_type": tags.damage_type.as_ref().map(project_damage_type),
        "debuff_immunity": tags.debuff_immunity.as_ref().map(project_debuff_immunity),
        "dispel": tags.dispel.as_ref().map(project_dispel),
        "innate": tags.innate,
        "breakable": tags.breakable,
        "has_scepter_upgrade": tags.has_scepter_upgrade,
        "has_shard_upgrade": tags.has_shard_upgrade,
        "granted_by_scepter": tags.granted_by_scepter,
        "granted_by_shard": tags.granted_by_shard,
        "scepter_variant": tags.scepter_variant,
        "shard_variant": tags.shard_variant,
        "max_level": tags.max_level,
    })
}

fn project_modifier(modifier: &ValueModifier) -> Json {
    let source = match &modifier.source {
        ModifierSource::Scepter(id) => json!(["scepter", id]),
        ModifierSource::Shard(id) => json!(["shard", id]),
        ModifierSource::Facet(name) => json!(["facet", name]),
        ModifierSource::Talent(key) => json!(["talent", key]),
        other => panic!("unhandled ModifierSource: {other:?}"),
    };
    let op = match modifier.op {
        ModifierOp::Add => "add",
        ModifierOp::Sub => "sub",
        ModifierOp::Mul => "mul",
        ModifierOp::Set => "set",
        ModifierOp::PercentAdd => "percent_add",
        ModifierOp::PercentSub => "percent_sub",
        other => panic!("unhandled ModifierOp: {other:?}"),
    };
    json!([modifier.key, source, op, f64_bits(&modifier.values)])
}

fn project_raw_value(value: &RawAbilityValue) -> Json {
    json!({
        "levels": f64_bits(&value.levels),
        "modifiers": rows(&value.modifiers, project_modifier),
        "conditional": value
            .conditional
            .iter()
            .map(|(k, v)| (k.clone(), project_raw_value(v)))
            .collect::<BTreeMap<_, _>>(),
        "attributes": value.attributes,
        "spell_amp": value.spell_amp,
        "damage_type": value.damage_type.as_ref().map(project_damage_type),
        "aoe_affected": value.aoe_affected,
        "curio_affected": value.curio_affected,
        "hero_levelup": value.hero_levelup.map(f64::to_bits),
        "levelup_interval": value.levelup_interval,
        "requires_scepter": value.requires_scepter,
        "requires_shard": value.requires_shard,
        "dynamic_value": value.dynamic_value,
        "level_key": value.level_key,
        "display_type": value.display_type,
    })
}

fn project_definition(def: &AbilityDefinition) -> Json {
    json!({
        "base": def.base,
        "fields": def.fields,
        "tags": project_tags(&def.tags),
        "values": def
            .values
            .iter()
            .map(|(k, v)| (k.clone(), project_raw_value(v)))
            .collect::<BTreeMap<_, _>>(),
    })
}

fn project_ability_strings(strings: &RawAbilityStrings<'_>) -> Json {
    json!({
        "title": strings.title,
        "description": strings.description,
        "lore": strings.lore,
        "scepter_description": strings.scepter_description,
        "shard_description": strings.shard_description,
        "facet_descriptions": strings.facet_descriptions,
        "notes": rows(&strings.notes, |n| json!([n.number, n.text])),
        "value_labels": strings.value_labels,
    })
}

fn project_facet_strings(strings: &RawFacetStrings<'_>) -> Json {
    json!({
        "title": strings.title,
        "description": strings.description,
        "lore": strings.lore,
        "notes": rows(&strings.notes, |n| json!([n.number, n.text])),
    })
}

fn project_hero(hero: &Hero, data: &TooltipData) -> Json {
    let facet_row = |facet: &Facet| {
        json!({
            "name": facet.name,
            "deprecated": facet.deprecated,
            "icon": facet.icon,
            "color": facet.color,
            "gradient": facet.gradient,
            "abilities": rows(&facet.abilities, |a| json!([a.name, a.replaces, a.auto_level])),
            "strings": data.facet_strings(&facet.name).as_ref().map(project_facet_strings),
        })
    };
    json!({
        "enabled": hero.enabled,
        "slots": hero.slots,
        "definitions": hero.definitions,
        "facets": rows(&hero.facets, facet_row),
    })
}

fn synthetic_tooltips() -> Vec<u8> {
    let abilities_loc = br#""lang" { "Tokens" {
        "DOTA_Tooltip_ability_sample_bolt" "Sample Bolt"
        "DOTA_Tooltip_ability_sample_bolt_Description" "Deals %damage% damage across %radius% units."
        "DOTA_Tooltip_ability_sample_bolt_damage" "DAMAGE:"
        "DOTA_Tooltip_ability_sample_bolt_Note0" "Pierces clones."
        "DOTA_Tooltip_ability_sample_bolt_scepter_description" "Doubles bolt range."
        "DOTA_Tooltip_facet_sample_focus" "Focused"
        "DOTA_Tooltip_facet_sample_focus_Description" "Reduces cooldown."
    }}"#;
    let labels_loc = br#""lang" { "Tokens" {
        "dota_ability_variable_damage" "DAMAGE"
    }}"#;
    let hero_script = br#""DOTAAbilities" {
        "sample_bolt_base" {
            "AbilityBehavior" "DOTA_ABILITY_BEHAVIOR_UNIT_TARGET"
            "AbilityUnitDamageType" "DAMAGE_TYPE_MAGICAL"
            "AbilityCooldown" "10 8"
            "AbilityValues" {
                "damage" {
                    "value" "80 140 200"
                    "CalculateSpellDamageTooltip" "1"
                    "special_bonus_scepter" "+60"
                    "special_bonus_facet_sample_focus" {
                        "value" "100 175 250"
                        "special_bonus_unique_sample_1" "+25%"
                    }
                }
                "radius" {
                    "value" "300"
                    "affected_by_aoe_increase" "1"
                }
            }
        }
        "sample_bolt" {
            "_base" "sample_bolt_base"
            "HasScepterUpgrade" "1"
            "AbilityManaCost" "90 100 110"
        }
    }
    "DOTAHeroes" {
        "npc_dota_hero_sample" {
            "Enabled" "1"
            "Ability1" "sample_bolt"
            "Facets" {
                "sample_focus" {
                    "Icon" "cooldown"
                    "Color" "Blue"
                    "GradientID" "2"
                }
            }
        }
    }"#;
    let data =
        TooltipData::read(abilities_loc, labels_loc, &[hero_script]).expect("synthetic tooltips");
    bytes(json!({
        "definition": data.definition("sample_bolt").map(project_definition),
        "strings": data.ability_strings("sample_bolt").as_ref().map(project_ability_strings),
        "hero": data.hero("npc_dota_hero_sample").map(|h| project_hero(h, &data)),
        "variable_damage": data.variable_label("damage"),
    }))
}

fn synthetic_shops() -> Vec<u8> {
    let shops_txt = br#""dota_shops" {
        "consumables" { "item" "item_flask" }
        "attributes" { "item" "item_branches" }
        "secretshop" { "item" "item_energy_booster" }
    }"#;
    let items_txt = br#""DOTAAbilities" {
        "item_flask" { "ID" "39" "ItemCost" "100" "ItemPurchasable" "1" }
        "item_branches" { "ID" "16" "ItemCost" "50" "ItemPurchasable" "1" }
        "item_energy_booster" { "ID" "59" "ItemCost" "800" "ItemPurchasable" "1" "SecretShop" "1" }
        "item_recipe_wand" {
            "ID" "100"
            "ItemCost" "150"
            "ItemRecipe" "1"
            "ItemResult" "item_wand"
            "ItemRequirements" { "01" "item_branches;item_branches*" }
        }
        "item_wand" { "ID" "36" "ItemCost" "250" "ItemPurchasable" "1" }
    }"#;
    let neutral_txt = br#""neutral_items" {
        "madstone_no_limit_time" "35:00"
        "1" {
            "start_time" "5:00"
            "trinket_options" "4"
            "enhancement_options" "4"
            "craft_cost" "5"
            "recraft_cost" "10"
            "xp_bonus" "150"
            "items" { "item_branches" "1" }
            "enhancements" { "item_flask" "1" }
        }
    }"#;
    let catalog = shops::catalog(shops_txt, items_txt, neutral_txt).expect("synthetic catalog");
    project_shop_catalog(&catalog)
}

fn synthetic_portraits() -> Vec<u8> {
    let script = br#""Portraits" {
        "models/heroes/sample/sample.vmdl" {
            "PortraitLightPosition" "10 20 30"
            "PortraitLightAngles" "40 50 0"
            "PortraitLightFOV" "60"
            "PortraitLightDistance" "200"
            "PortraitLightColor" "255 200 180"
            "PortraitLightScale" "1.5"
            "PortraitShadowColor" "30 30 40"
            "PortraitShadowScale" "2.0"
            "PortraitAmbientColor" "100 110 120"
            "PortraitAmbientDirection" "0 0 -1"
            "PortraitAmbientScale" "0.75"
            "PortraitBackgroundTexture" "materials/vgui/hud/heroportraits/portraitbackground_sample.vmat"
            "PortraitBackgroundColor1" "0.1 0.2 0.3"
            "PortraitBackgroundColor2" "0.4 0.5 0.6"
            "cameras" {
                "default" {
                    "PortraitPosition" "1 2 3"
                    "PortraitAngles" "4 5 6"
                    "PortraitFOV" "25"
                    "PortraitFar" "1000"
                }
            }
        }
    }"#;
    let framed = portraits::framings(script, &[("Sample", "models/heroes/sample/sample.vmdl")])
        .expect("synthetic portrait");
    project_portraits(&framed)
}

fn synthetic_items_game() -> Vec<u8> {
    let script = br#""items_game" {
        "items" {
            "42" {
                "name" "Sample Cape"
                "prefab" "wearable"
                "item_slot" "back"
                "model_player" "models/items/sample/cape.vmdl"
                "used_by_heroes" { "npc_dota_hero_sample" "1" }
                "visuals" {
                    "asset_modifier0" {
                        "type" "particle"
                        "asset" "particles/base.vpcf"
                        "modifier" "particles/custom.vpcf"
                    }
                }
            }
        }
    }"#;
    let items = items_game::read_hero_items(script).expect("synthetic items_game");
    project_items_game(&items)
}

fn synthetic_gridnav() -> Vec<u8> {
    let mut raw = Vec::new();
    raw.extend_from_slice(&0xFADE_BEAD_u32.to_le_bytes());
    raw.extend_from_slice(&64.0_f32.to_le_bytes());
    raw.extend_from_slice(&32.0_f32.to_le_bytes());
    raw.extend_from_slice(&32.0_f32.to_le_bytes());
    raw.extend_from_slice(&4_u32.to_le_bytes());
    raw.extend_from_slice(&3_u32.to_le_bytes());
    raw.extend_from_slice(&(-2_i32).to_le_bytes());
    raw.extend_from_slice(&(-1_i32).to_le_bytes());
    raw.extend_from_slice(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
    let nav = GridNav::read(&raw).expect("synthetic gridnav");
    let mut cells = Vec::new();
    for dy in 0..nav.height as i32 {
        for dx in 0..nav.width as i32 {
            let x = nav.min[0] + dx;
            let y = nav.min[1] + dy;
            cells.push((x, y, nav.flags(x, y), nav.walkable(x, y)));
        }
    }
    bytes(json!({
        "edge": nav.edge.to_bits(),
        "center": nav.center.map(f32::to_bits),
        "width": nav.width,
        "height": nav.height,
        "min": nav.min,
        "cells": cells,
    }))
}

fn dota_tooltips_raw(install: &Install) -> Vec<u8> {
    let abilities_loc = install.read("resource/localization/abilities_english.txt");
    let labels_loc = install.read("resource/localization/dota_english.txt");
    let script_paths = [
        "scripts/npc/items.txt",
        "scripts/npc/npc_abilities.txt",
        "scripts/npc/heroes/npc_dota_hero_pudge.txt",
        "scripts/npc/heroes/npc_dota_hero_lion.txt",
        "scripts/npc/heroes/npc_dota_hero_rubick.txt",
        "scripts/npc/heroes/npc_dota_hero_zuus.txt",
    ];
    let script_bytes: Vec<Vec<u8>> = script_paths.iter().map(|path| install.read(path)).collect();
    let script_slices: Vec<&[u8]> = script_bytes.iter().map(Vec::as_slice).collect();
    let data = TooltipData::read(&abilities_loc, &labels_loc, &script_slices)
        .expect("Dota build 6997 raw TooltipData");

    let abilities = [
        "item_blink",
        "lion_impale",
        "pudge_meat_hook",
        "rubick_spell_steal",
        "zuus_static_field",
    ];
    let heroes = [
        "npc_dota_hero_lion",
        "npc_dota_hero_pudge",
        "npc_dota_hero_rubick",
        "npc_dota_hero_zuus",
    ];
    let projected_abilities: BTreeMap<_, _> = abilities
        .into_iter()
        .map(|name| {
            let def = data
                .definition(name)
                .unwrap_or_else(|| panic!("missing definition {name}"));
            let strings = data.ability_strings(name);
            (
                name,
                json!({
                    "definition": project_definition(def),
                    "strings": strings.as_ref().map(project_ability_strings),
                }),
            )
        })
        .collect();
    let projected_heroes: BTreeMap<_, _> = heroes
        .into_iter()
        .map(|name| {
            let hero = data
                .hero(name)
                .unwrap_or_else(|| panic!("missing hero {name}"));
            (name, project_hero(hero, &data))
        })
        .collect();

    bytes(json!({
        "abilities": projected_abilities,
        "heroes": projected_heroes,
    }))
}

fn project_shop_catalog(catalog: &shops::Catalog) -> Vec<u8> {
    let choices = |choice: &shops::NeutralChoice| json!([choice.item, choice.weight]);
    bytes(json!({
        "categories": rows(&catalog.categories, |category| json!([category.name, category.items])),
        "items": catalog.items.iter().map(|(name, item)| json!([
            name, item.id, item.cost, item.purchasable, item.recipe, item.secret_shop,
            item.neutral_trinket, item.neutral_enhancement, item.neutral_token_tier, item.tags,
        ])).collect::<Vec<_>>(),
        "recipes": catalog.recipes.iter().map(|(name, recipes)| json!([
            name, rows(recipes, |recipe| json!([
                recipe.item, recipe.result, recipe.consumes_charges,
                rows(&recipe.alternatives, |alt| json!([
                    alt.key, rows(&alt.components, |part| json!([part.item, part.marked])),
                ])),
            ])),
        ])).collect::<Vec<_>>(),
        "neutral_tiers": rows(&catalog.neutral_tiers, |tier| json!([
            tier.number, tier.start_time, tier.trinket_options, tier.enhancement_options,
            tier.craft_cost, tier.recraft_cost, tier.xp_bonus,
            rows(&tier.pools, |pool| json!([pool.name, pool.options, rows(&pool.items, choices)])),
            rows(&tier.enhancements, |group| json!([group.name, rows(&group.items, choices)])),
        ])),
        "madstone_no_limit_time": catalog.madstone_no_limit_time,
    }))
}

fn dota_shop_catalog(install: &Install) -> Vec<u8> {
    let catalog = shops::catalog(
        &install.read("scripts/shops.txt"),
        &install.read("scripts/npc/items.txt"),
        &install.read("scripts/npc/neutral_items.txt"),
    )
    .expect("Dota shop catalog");
    assert!(!catalog.recipes.is_empty());
    project_shop_catalog(&catalog)
}

fn project_portraits(framed: &portraits::Framed) -> Vec<u8> {
    let refusal = |refusal: &portraits::Refusal| json!([refusal.label, refusal.why]);
    bytes(json!({
        "framings": rows(&framed.framings, |framing| {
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
                framing.background.as_ref().map(|back| json!([back.material, vectors(&back.tints)])),
            ])
        }),
        "refused": rows(&framed.refused, refusal),
        "left_out": rows(&framed.left_out, refusal),
    }))
}

fn dota_portrait_framing(install: &Install) -> Vec<u8> {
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
    project_portraits(&framed)
}

fn project_items_game(items: &[items_game::HeroItem]) -> Vec<u8> {
    bytes(json!(rows(items, |item| {
        let modifiers = rows(&item.modifiers, |modifier| {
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
    })))
}

fn dota_items_game(install: &Install) -> Vec<u8> {
    let script = install.read("scripts/items/items_game.txt");
    let items = items_game::read_hero_items(&script).expect("Dota hero cosmetics");
    assert!(items.len() > 10_000);
    project_items_game(&items)
}
