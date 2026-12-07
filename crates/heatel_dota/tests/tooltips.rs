//! Raw tooltip data parsed from Dota 2 localization and script files.

use heatel::{DirSource, Vpk};
use heatel_dota::find_game_dir;
use heatel_dota::tooltips::{ModifierOp, ModifierSource, RawNote, TooltipData};

#[test]
fn n_form_title_raw_labels_and_notes_are_preserved_without_rendering() {
    let localization = b"\
\"DOTA_Tooltip_ability_item_stone:n\" \"Stone\"\n\
\"DOTA_Tooltip_ability_item_stone_bonus_health\" \"+$health\"\n\
\"DOTA_Tooltip_ability_item_stone_Note0\" \"Does not stack.\"\n\
\"DOTA_Ability_Variable_health\" \"Health\"\n";
    let script = b"\"DOTAAbilities\" { \"item_stone\" { \"ItemCost\" \"900\" \
        \"AbilityValues\" { \"bonus_health\" \"150\" } } }";
    let data = TooltipData::read(localization, b"", &[script]).unwrap();
    let strings = data
        .ability_strings("item_stone")
        .expect("item_stone strings");
    assert_eq!(strings.title, Some("Stone"));
    assert_eq!(strings.value_labels.get("bonus_health"), Some(&"+$health"));
    assert_eq!(data.variable_label("health"), Some("Health"));
    assert_eq!(
        strings.notes,
        [RawNote {
            number: 0,
            text: "Does not stack."
        }]
    );
    let def = data.definition("item_stone").unwrap();
    assert_eq!(def.fields.get("ItemCost").map(String::as_str), Some("900"));
    assert_eq!(def.value("bonus_health").unwrap().levels, [150.0]);
}

#[test]
fn plain_title_takes_precedence_over_n_form_and_missing_returns_none() {
    let localization = b"\
\"DOTA_Tooltip_ability_item_stone\" \"Plain\"\n\
\"DOTA_Tooltip_ability_item_stone:n\" \"Form\"\n";
    let data = TooltipData::read(localization, b"", &[b"\"DOTAAbilities\" {}"]).unwrap();
    assert_eq!(
        data.ability_strings("item_stone").unwrap().title,
        Some("Plain")
    );
    assert!(data.ability_strings("item_missing").is_none());
    assert!(data.definition("item_missing").is_none());
}

#[test]
#[ignore = "needs a local Dota 2 install"]
fn build_6997_raw_tooltip_data_reads_items_abilities_and_heroes() {
    let dota = std::env::var_os("HEATEL_DOTA_PATH").map(std::path::PathBuf::from);
    let src = DirSource::new(
        find_game_dir(dota.as_deref()).expect("Dota 2 not found; set HEATEL_DOTA_PATH"),
    );
    let pak = Vpk::open(&src, "pak01_dir.vpk").unwrap();
    let abilities = pak
        .read_file(&src, "resource/localization/abilities_english.txt")
        .unwrap();
    let labels = pak
        .read_file(&src, "resource/localization/dota_english.txt")
        .unwrap();
    let mut scripts = vec![
        pak.read_file(&src, "scripts/npc/items.txt").unwrap(),
        pak.read_file(&src, "scripts/npc/npc_abilities.txt")
            .unwrap(),
    ];
    for hero in ["pudge", "lion", "rubick", "zuus", "night_stalker"] {
        let path = format!("scripts/npc/heroes/npc_dota_hero_{hero}.txt");
        scripts.push(pak.read_file(&src, &path).unwrap());
    }
    let refs: Vec<&[u8]> = scripts.iter().map(Vec::as_slice).collect();
    let data = TooltipData::read(&abilities, &labels, &refs).unwrap();

    assert!(data.hero("npc_dota_hero_pudge").unwrap().enabled);
    let hook = data.definition("pudge_meat_hook").unwrap();
    assert!(!hook.value("damage").unwrap().levels.is_empty());
    assert!(
        data.ability_strings("pudge_meat_hook")
            .unwrap()
            .title
            .is_some()
    );

    // Zeus Static Field: hero_levelup authored raw without evaluating.
    let static_field = data.definition("zuus_static_field").unwrap();
    let hp_pct = static_field.value("damage_health_pct").unwrap();
    assert!(hp_pct.hero_levelup.is_some());

    // Ensure parsed modifier enums cover real Dota scepter/shard/talent entries.
    let all_mods: Vec<_> = data
        .definitions()
        .values()
        .flat_map(|def| def.values.values())
        .flat_map(|val| &val.modifiers)
        .collect();
    assert!(
        all_mods
            .iter()
            .any(|m| matches!(m.source, ModifierSource::Scepter(_)))
    );
    assert!(
        all_mods
            .iter()
            .any(|m| matches!(m.source, ModifierSource::Shard(_)))
    );
    assert!(
        all_mods
            .iter()
            .any(|m| matches!(m.source, ModifierSource::Talent(_)))
    );
    assert!(all_mods.iter().any(|m| m.op == ModifierOp::Add));
}
