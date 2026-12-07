//! Raw Dota 2 tooltip definitions, hero metadata, and localization strings from multipart scripts.
#![no_main]

use heatel::fuzzing::files;
use heatel::keyvalues::{localization_table, text};
use heatel_dota::tooltips::TooltipData;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let parts: Vec<_> = files::split(data)
        .into_iter()
        .map(|(_, bytes)| bytes)
        .collect();
    let dota = parts.get(1).copied().unwrap_or_default();
    let scripts = parts.get(2..).unwrap_or_default();
    let Ok(parsed) = TooltipData::read(parts[0], dota, scripts) else {
        return;
    };
    let localized = text(parts[0]).map(localization_table).unwrap_or_default();
    let names = localized.keys().filter_map(|key| {
        key.strip_prefix("dota_tooltip_ability_")
            .or_else(|| key.strip_prefix("dota_tooltip_facet_"))
            .or_else(|| key.strip_prefix("dota_tooltip_modifier_"))
    });
    for name in parsed.definition_names().take(32).chain(names.take(32)) {
        let _ = parsed.definition(name);
        let _ = parsed.ability_strings(name);
        let _ = parsed.facet_strings(name);
        let _ = parsed.modifier_strings(name);
    }
    for hero in parsed.heroes().values().take(32) {
        for facet in hero.facets.iter().take(16) {
            let _ = parsed.facet_strings(&facet.name);
        }
    }
});
