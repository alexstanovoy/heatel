//! Raw Dota 2 tooltip and ability/item/hero script data parsed from KeyValues and localization
//! text files.
//!
//! This module owns strictly file parsing (`abilities_english.txt`, `dota_english.txt`,
//! `items.txt`, `npc_abilities.txt`, and `heroes/*.txt`) into passive, immutable data structures.
//! It performs no runtime value evaluation, hero-level growth arithmetic, level formatting, or
//! HTML/placeholder rendering.

use std::collections::{BTreeMap, HashMap};

use heatel::keyvalues::{Kv, decode_text, ordered_localization_table, parse_kv_in, text};
use heatel::{Budget, Result};

const PREFIX: &str = "dota_tooltip_ability_";
const NAME_FORM: &str = ":n";
const VARIABLE: &str = "dota_ability_variable_";
const MAX_INHERITANCE_DEPTH: usize = 16;

/// How an ability interacts with debuff immunity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DebuffImmunity {
    /// Pierces immunity for the targets covered by the script flag.
    Pierces,
    /// Does not pierce immunity.
    Blocked,
    /// Pierces allied immunity only.
    AlliesOnly,
    /// A script value outside the known set.
    Other(String),
}

/// Which dispels can remove an ability's effect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Dispel {
    /// A basic or strong dispel can remove the effect.
    Basic,
    /// Only a strong dispel can remove the effect.
    Strong,
    /// Dispels cannot remove the effect.
    None,
    /// A script value outside the known set.
    Other(String),
}

/// Damage type declared in an ability or value script.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DamageType {
    /// Physical damage.
    Physical,
    /// Magical damage.
    Magical,
    /// Pure damage.
    Pure,
    /// Composite damage.
    Composite,
    /// Health removal.
    HealthRemoval,
    /// The script explicitly specifies no damage type.
    None,
    /// A script value outside the known set.
    Other(String),
}

impl DamageType {
    fn parse(value: &str) -> Self {
        match value {
            "DAMAGE_TYPE_PHYSICAL" => Self::Physical,
            "DAMAGE_TYPE_MAGICAL" => Self::Magical,
            "DAMAGE_TYPE_PURE" => Self::Pure,
            "DAMAGE_TYPE_COMPOSITE" => Self::Composite,
            "DAMAGE_TYPE_HP_REMOVAL" => Self::HealthRemoval,
            "DAMAGE_TYPE_NONE" => Self::None,
            other => Self::Other(other.to_owned()),
        }
    }
}

/// Script properties declared on an ability or item block.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AbilityTags {
    /// Behavior flags including target mode, passive, toggle and channeling.
    pub behavior: Vec<String>,
    /// Target team flags.
    pub target_team: Vec<String>,
    /// Target unit type flags.
    pub target_type: Vec<String>,
    /// Additional unit target restrictions.
    pub target_flags: Vec<String>,
    /// Script damage type.
    pub damage_type: Option<DamageType>,
    /// Debuff immunity interaction, when the script specifies it.
    pub debuff_immunity: Option<DebuffImmunity>,
    /// Dispel interaction, when the script specifies it.
    pub dispel: Option<Dispel>,
    /// Whether the script marks the ability as innate or shows it in the innate UI.
    pub innate: bool,
    /// Whether Break disables the ability.
    pub breakable: Option<bool>,
    /// Whether Scepter upgrades this ability.
    pub has_scepter_upgrade: bool,
    /// Whether Shard upgrades this ability.
    pub has_shard_upgrade: bool,
    /// Whether Scepter grants this ability.
    pub granted_by_scepter: bool,
    /// Whether Shard grants this ability.
    pub granted_by_shard: bool,
    /// ID selecting the ability's numbered Scepter bonus.
    pub scepter_variant: Option<u32>,
    /// ID selecting the ability's numbered Shard bonus.
    pub shard_variant: Option<u32>,
    /// Script limit on ability level, if supplied.
    pub max_level: Option<usize>,
}

impl AbilityTags {
    fn from_fields(fields: &BTreeMap<String, String>) -> Self {
        let get = |key| fields.get(key).map(String::as_str);
        let flag = |key| get(key).is_some_and(Kv::is_truthy);
        let behavior = flags(get("AbilityBehavior"));
        Self {
            innate: flag("Innate")
                || behavior
                    .iter()
                    .any(|flag| flag == "DOTA_ABILITY_BEHAVIOR_INNATE_UI"),
            behavior,
            target_team: flags(get("AbilityUnitTargetTeam")),
            target_type: flags(get("AbilityUnitTargetType")),
            target_flags: flags(
                get("AbilityUnitTargetFlags").or_else(|| get("AbilityUnitTargetFlag")),
            ),
            damage_type: get("DamageTypeTooltip")
                .or_else(|| get("AbilityUnitDamageType"))
                .map(DamageType::parse),
            debuff_immunity: get("SpellImmunityType").map(|value| match value {
                "SPELL_IMMUNITY_ENEMIES_YES" | "SPELL_IMMUNITY_ALLIES_YES" => {
                    DebuffImmunity::Pierces
                }
                "SPELL_IMMUNITY_ENEMIES_NO" | "SPELL_IMMUNITY_ALLIES_NO" => DebuffImmunity::Blocked,
                "SPELL_IMMUNITY_ALLIES_YES_ENEMIES_NO" => DebuffImmunity::AlliesOnly,
                other => DebuffImmunity::Other(other.to_owned()),
            }),
            dispel: get("SpellDispellableType").map(|value| match value {
                "SPELL_DISPELLABLE_YES" => Dispel::Basic,
                "SPELL_DISPELLABLE_YES_STRONG" => Dispel::Strong,
                "SPELL_DISPELLABLE_NO" => Dispel::None,
                other => Dispel::Other(other.to_owned()),
            }),
            breakable: get("IsBreakable").map(Kv::is_truthy),
            has_scepter_upgrade: flag("HasScepterUpgrade"),
            has_shard_upgrade: flag("HasShardUpgrade"),
            granted_by_scepter: flag("IsGrantedByScepter"),
            granted_by_shard: flag("IsGrantedByShard"),
            scepter_variant: get("ScepterUpgradeID").and_then(|value| value.parse().ok()),
            shard_variant: get("ShardUpgradeID").and_then(|value| value.parse().ok()),
            max_level: get("MaxLevel").and_then(|value| value.parse().ok()),
        }
    }
}

/// Which upgrade, facet, or talent triggers a [`ValueModifier`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ModifierSource {
    /// `special_bonus_scepter` (`None`) or `special_bonus_scepter_<id>` (`Some(id)`).
    Scepter(Option<u32>),
    /// `special_bonus_shard` (`None`) or `special_bonus_shard_<id>` (`Some(id)`).
    Shard(Option<u32>),
    /// `special_bonus_facet_<name>`, storing `<name>`.
    Facet(String),
    /// Any other `special_bonus_*` key (talents or script bonuses), storing the full key.
    Talent(String),
}

impl ModifierSource {
    fn parse(key: &str) -> Self {
        if key == "special_bonus_scepter" {
            return Self::Scepter(None);
        }
        if let Some(suffix) = key.strip_prefix("special_bonus_scepter_")
            && let Ok(id) = suffix.parse::<u32>()
        {
            return Self::Scepter(Some(id));
        }
        if key == "special_bonus_shard" {
            return Self::Shard(None);
        }
        if let Some(suffix) = key.strip_prefix("special_bonus_shard_")
            && let Ok(id) = suffix.parse::<u32>()
        {
            return Self::Shard(Some(id));
        }
        if let Some(facet) = key.strip_prefix("special_bonus_facet_") {
            return Self::Facet(facet.to_owned());
        }
        Self::Talent(key.to_owned())
    }
}

/// Operator authored on a `special_bonus_*` value modifier expression.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ModifierOp {
    /// Additive delta (`+N`, plain `N`, or signed multi-level deltas).
    Add,
    /// Subtractive delta (`-N`; values hold positive magnitudes).
    Sub,
    /// Multiplicative factor (`xN` or `*N`).
    Mul,
    /// Override base value (`=N`).
    Set,
    /// Percentage increase (`+N%`, `N%`, or signed multi-level percentages).
    PercentAdd,
    /// Percentage decrease (`-N%`; values hold positive magnitudes).
    PercentSub,
}

/// One parsed inline `special_bonus_*` modifier entry inside an `AbilityValues` block.
#[derive(Clone, Debug, PartialEq)]
pub struct ValueModifier {
    /// Raw KV1 key (`special_bonus_scepter_2`, `special_bonus_unique_*`, ...).
    pub key: String,
    /// Trigger source parsed from [`Self::key`].
    pub source: ModifierSource,
    /// Authored modifier operator.
    pub op: ModifierOp,
    /// Parsed per-level finite numeric operands.
    pub values: Vec<f64>,
}

/// Passive AST of one `AbilityValues` / `AbilitySpecial` / top-level stat entry as authored in
/// Valve's KV1 script. Does not evaluate or format values.
#[derive(Clone, Debug, PartialEq)]
pub struct RawAbilityValue {
    /// Base per-level finite numbers from a plain string or `"value"` key.
    pub levels: Vec<f64>,
    /// Parsed inline `special_bonus_*` modifiers in script order.
    pub modifiers: Vec<ValueModifier>,
    /// Nested `special_bonus_*` sub-blocks carrying their own values and modifiers.
    pub conditional: BTreeMap<String, RawAbilityValue>,
    /// Raw KV1 attributes (excluding `"value"`), preserving order and duplicates.
    pub attributes: Vec<(String, String)>,
    /// Raw `CalculateSpellDamageTooltip` flag.
    pub spell_amp: bool,
    /// Raw `DamageTypeTooltip` parsed damage type, when authored.
    pub damage_type: Option<DamageType>,
    /// Raw `affected_by_aoe_increase` flag.
    pub aoe_affected: bool,
    /// Raw `affected_by_curio_bonus` flag.
    pub curio_affected: bool,
    /// Raw `hero_levelup` float, when authored.
    pub hero_levelup: Option<f64>,
    /// Raw `levelup_interval` integer (defaults to `1` when absent or `0`).
    pub levelup_interval: u32,
    /// Raw `RequiresScepter` flag.
    pub requires_scepter: bool,
    /// Raw `RequiresShard` flag.
    pub requires_shard: bool,
    /// Raw `dynamic_value` flag.
    pub dynamic_value: bool,
    /// Raw `levelkey` attribute (such as `"quaslevel"`), when authored.
    pub level_key: Option<String>,
    /// Raw `display_type` attribute (such as `"PERCENTAGE"`), when authored.
    pub display_type: Option<String>,
}

impl Default for RawAbilityValue {
    fn default() -> Self {
        Self {
            levels: Vec::new(),
            modifiers: Vec::new(),
            conditional: BTreeMap::new(),
            attributes: Vec::new(),
            spell_amp: false,
            damage_type: None,
            aoe_affected: false,
            curio_affected: false,
            hero_levelup: None,
            levelup_interval: 1,
            requires_scepter: false,
            requires_shard: false,
            dynamic_value: false,
            level_key: None,
            display_type: None,
        }
    }
}

impl RawAbilityValue {
    /// Returns the first raw attribute value with exact key `name`, when present.
    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    fn parse(node: &Kv) -> Self {
        let block = node.children();
        let levels = levels(node.as_str().or_else(|| node.nonempty("value")));
        let conditional: BTreeMap<String, RawAbilityValue> = block
            .iter()
            .filter(|(key, value)| key.starts_with("special_bonus_") && value.block().is_some())
            .map(|(key, value)| (key.clone(), Self::parse(value)))
            .collect();
        let attributes: Vec<(String, String)> = block
            .iter()
            .filter_map(|(key, value)| {
                (key != "value").then_some((key.clone(), value.as_str()?.to_owned()))
            })
            .collect();
        let mut parsed = Self {
            levels,
            conditional,
            attributes,
            ..Self::default()
        };
        parsed.refresh_derived();
        parsed
    }

    fn refresh_derived(&mut self) {
        self.modifiers = self
            .attributes
            .iter()
            .filter(|(key, _)| key.starts_with("special_bonus_"))
            .filter_map(|(key, raw)| parse_modifier(key, raw))
            .collect();
        self.spell_amp = self
            .attribute("CalculateSpellDamageTooltip")
            .is_some_and(Kv::is_truthy);
        self.damage_type = self.attribute("DamageTypeTooltip").map(DamageType::parse);
        self.aoe_affected = self
            .attribute("affected_by_aoe_increase")
            .is_some_and(Kv::is_truthy);
        self.curio_affected = self
            .attribute("affected_by_curio_bonus")
            .is_some_and(Kv::is_truthy);
        self.hero_levelup = self.attribute("hero_levelup").and_then(finite);
        self.levelup_interval = self
            .attribute("levelup_interval")
            .and_then(|value| value.parse::<u32>().ok())
            .filter(|&value| value > 0)
            .unwrap_or(1);
        self.requires_scepter = self.attribute("RequiresScepter").is_some_and(Kv::is_truthy);
        self.requires_shard = self.attribute("RequiresShard").is_some_and(Kv::is_truthy);
        self.dynamic_value = self.attribute("dynamic_value").is_some_and(Kv::is_truthy);
        self.level_key = self
            .attribute("levelkey")
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        self.display_type = self
            .attribute("display_type")
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
    }
}

/// Resolved KV1 definition for one ability or item (with `_base` / `BaseClass` inheritance applied).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AbilityDefinition {
    /// Immediate `_base` or `BaseClass` parent name (lowercased), when declared.
    pub base: Option<String>,
    /// Merged flat string fields from the inheritance chain.
    pub fields: BTreeMap<String, String>,
    /// Parsed tags derived from [`Self::fields`].
    pub tags: AbilityTags,
    /// Merged `AbilityValues`, `AbilitySpecial`, and top-level numeric fields (lowercased keys).
    pub values: BTreeMap<String, RawAbilityValue>,
}

impl AbilityDefinition {
    /// Looks up a parsed value by name, ASCII case-insensitively.
    pub fn value(&self, name: &str) -> Option<&RawAbilityValue> {
        self.values.get(&name.to_ascii_lowercase())
    }
}

/// An ability associated with a facet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FacetAbility {
    /// Ability granted or modified by the facet.
    pub name: String,
    /// Ability this replaces, if specified.
    pub replaces: Option<String>,
    /// Whether the game automatically levels this ability.
    pub auto_level: Option<bool>,
}

/// One facet record in a hero script.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facet {
    /// Script facet name.
    pub name: String,
    /// Whether the build marks this facet deprecated.
    pub deprecated: bool,
    /// Icon name.
    pub icon: Option<String>,
    /// Color key.
    pub color: Option<String>,
    /// Gradient index.
    pub gradient: Option<u32>,
    /// Abilities granted or replaced when the facet is active.
    pub abilities: Vec<FacetAbility>,
}

/// A hero's declared ability slots, definitions and facets.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hero {
    /// Whether the script enables this hero.
    pub enabled: bool,
    /// Numbered `AbilityN` slots by slot number, with empty slots omitted.
    pub slots: BTreeMap<u32, String>,
    /// Every ability defined in this hero script, in file order.
    pub definitions: Vec<String>,
    /// Facet records in script order, including deprecated facets.
    pub facets: Vec<Facet>,
}

/// One numbered Alt-note in raw localization form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawNote<'a> {
    /// Localization suffix number (`_note<number>`), preserving gaps in the sequence.
    pub number: u32,
    /// Verbatim unrendered localization string.
    pub text: &'a str,
}

/// Raw unrendered localization strings for one ability or item (verbatim Valve markup, `%var%`,
/// and `$variable` tokens).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RawAbilityStrings<'a> {
    /// Display title (`dota_tooltip_ability_<name>` or `:n` fallback).
    pub title: Option<&'a str>,
    /// Main description (`_description`).
    pub description: Option<&'a str>,
    /// Flavor text (`_lore`).
    pub lore: Option<&'a str>,
    /// Scepter description (`_scepter_description` or `_aghanim_description`).
    pub scepter_description: Option<&'a str>,
    /// Shard description (`_shard_description`).
    pub shard_description: Option<&'a str>,
    /// Ability-specific facet descriptions (`_facet_<name>`), keyed by facet name.
    pub facet_descriptions: BTreeMap<&'a str, &'a str>,
    /// Numbered Alt-notes in numeric order.
    pub notes: Vec<RawNote<'a>>,
    /// Raw stat labels (`dota_tooltip_ability_<name>_<key>`), keyed by lowercased value name.
    pub value_labels: BTreeMap<&'a str, &'a str>,
}

impl RawAbilityStrings<'_> {
    fn is_empty(&self) -> bool {
        self.title.is_none()
            && self.description.is_none()
            && self.lore.is_none()
            && self.scepter_description.is_none()
            && self.shard_description.is_none()
            && self.facet_descriptions.is_empty()
            && self.notes.is_empty()
            && self.value_labels.is_empty()
    }
}

/// Raw unrendered localization strings for one hero facet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RawFacetStrings<'a> {
    /// Display title (`dota_tooltip_facet_<name>` or `:n` fallback).
    pub title: Option<&'a str>,
    /// Main description (`_description`).
    pub description: Option<&'a str>,
    /// Flavor text (`_lore`).
    pub lore: Option<&'a str>,
    /// Numbered Alt-notes in numeric order.
    pub notes: Vec<RawNote<'a>>,
}

impl RawFacetStrings<'_> {
    fn is_empty(&self) -> bool {
        self.title.is_none()
            && self.description.is_none()
            && self.lore.is_none()
            && self.notes.is_empty()
    }
}

/// Raw unrendered localization strings for one modifier/buff tooltip.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RawModifierStrings<'a> {
    /// Display title (`dota_tooltip_modifier_<name>` or `:n` fallback).
    pub title: Option<&'a str>,
    /// Main description (`_description`).
    pub description: Option<&'a str>,
    /// Flavor text (`_lore`).
    pub lore: Option<&'a str>,
    /// Numbered Alt-notes in numeric order.
    pub notes: Vec<RawNote<'a>>,
}

impl RawModifierStrings<'_> {
    fn is_empty(&self) -> bool {
        self.title.is_none()
            && self.description.is_none()
            && self.lore.is_none()
            && self.notes.is_empty()
    }
}

/// Raw parsed Dota 2 tooltip localization tables, hero metadata, and ability/item definitions.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TooltipData {
    localization: BTreeMap<String, String>,
    heroes: BTreeMap<String, Hero>,
    definitions: BTreeMap<String, AbilityDefinition>,
}

#[derive(Debug, Default)]
struct RawDefinition {
    base: Option<String>,
    fields: BTreeMap<String, String>,
    values: BTreeMap<String, RawAbilityValue>,
}

impl TooltipData {
    /// Reads `abilities_english.txt`, `dota_english.txt`, and item, global ability, and hero
    /// scripts. Ability localization overwrites label localization on duplicate keys, and the
    /// first script definition wins on duplicate ability/item names.
    pub fn read(abilities_loc: &[u8], labels_loc: &[u8], scripts: &[&[u8]]) -> Result<Self> {
        let mut localization = ordered_localization_table(&decode_text(labels_loc)?);
        localization.extend(ordered_localization_table(&decode_text(abilities_loc)?));

        let mut raw_definitions: BTreeMap<String, RawDefinition> = BTreeMap::new();
        let mut heroes: BTreeMap<String, Hero> = BTreeMap::new();
        let mut budget = Budget::named("tooltip scripts");
        for script in scripts {
            budget.charge(script.len())?;
            let tree = parse_kv_in(text(script)?, &mut budget)?;
            read_script(&tree, &mut raw_definitions, &mut heroes);
        }

        let definitions = resolve_definitions(&raw_definitions, &mut budget)?;
        Ok(Self {
            localization,
            heroes,
            definitions,
        })
    }

    /// Returns the raw localization string for `key` (stripping a leading `#` and matching ASCII
    /// case-insensitively).
    pub fn localized(&self, key: &str) -> Option<&str> {
        let normalized = key.trim_start_matches('#').to_ascii_lowercase();
        self.localization.get(&normalized).map(String::as_str)
    }

    /// Returns the raw localization label for a `$var` token (`dota_ability_variable_<var>`).
    pub fn variable_label(&self, var: &str) -> Option<&str> {
        let key = format!("{VARIABLE}{}", var.to_ascii_lowercase());
        self.localization.get(&key).map(String::as_str)
    }

    /// Looks up a resolved ability or item definition by name (ASCII case-insensitively).
    pub fn definition(&self, name: &str) -> Option<&AbilityDefinition> {
        self.definitions.get(&name.to_ascii_lowercase())
    }

    /// Iterates all loaded item and ability definition names in sorted order.
    pub fn definition_names(&self) -> impl Iterator<Item = &str> {
        self.definitions.keys().map(String::as_str)
    }

    /// All resolved item and ability definitions keyed by lowercased script name.
    pub fn definitions(&self) -> &BTreeMap<String, AbilityDefinition> {
        &self.definitions
    }

    /// Looks up one hero record by script name (such as `"npc_dota_hero_pudge"`).
    pub fn hero(&self, name: &str) -> Option<&Hero> {
        self.heroes.get(name)
    }

    /// All heroes keyed by script name, including their ability slots and facet metadata.
    pub fn heroes(&self) -> &BTreeMap<String, Hero> {
        &self.heroes
    }

    /// Returns the raw unrendered localization strings for ability or item `name`, applying
    /// `_base` / `BaseClass` fallback for missing strings and stat labels.
    pub fn ability_strings(&self, name: &str) -> Option<RawAbilityStrings<'_>> {
        let lower = name.to_ascii_lowercase();
        let chain = self.base_chain(&lower);
        let mut strings = self.ability_strings_direct(&format!("{PREFIX}{lower}"));
        for base in chain.iter().skip(1) {
            let parent = self.ability_strings_direct(&format!("{PREFIX}{base}"));
            strings.title = strings.title.or(parent.title);
            strings.description = strings.description.or(parent.description);
            strings.lore = strings.lore.or(parent.lore);
            if strings.notes.is_empty() {
                strings.notes = parent.notes;
            }
            strings.scepter_description =
                strings.scepter_description.or(parent.scepter_description);
            strings.shard_description = strings.shard_description.or(parent.shard_description);
            for (facet, text) in parent.facet_descriptions {
                strings.facet_descriptions.entry(facet).or_insert(text);
            }
        }
        if let Some(definition) = self.definitions.get(&lower) {
            for key in definition.values.keys() {
                let label = chain.iter().find_map(|entry| {
                    self.localization
                        .get(&format!("{PREFIX}{entry}_{key}"))
                        .map(String::as_str)
                });
                if let Some(label) = label {
                    strings.value_labels.insert(key.as_str(), label);
                }
            }
        }
        (!strings.is_empty()).then_some(strings)
    }

    /// Returns the raw unrendered localization strings for facet `name`.
    pub fn facet_strings(&self, name: &str) -> Option<RawFacetStrings<'_>> {
        let prefix = format!("dota_tooltip_facet_{}", name.to_ascii_lowercase());
        let (title, description, lore, notes) = self.basic_strings(&prefix);
        let result = RawFacetStrings {
            title,
            description,
            lore,
            notes,
        };
        (!result.is_empty()).then_some(result)
    }

    /// Returns the raw unrendered localization strings for modifier `name`
    /// (with or without a leading `modifier_` prefix).
    pub fn modifier_strings(&self, name: &str) -> Option<RawModifierStrings<'_>> {
        let lower = name.to_ascii_lowercase();
        let stripped = lower.strip_prefix("modifier_").unwrap_or(&lower);
        let prefix = format!("dota_tooltip_modifier_{stripped}");
        let (title, description, lore, notes) = self.basic_strings(&prefix);
        let result = RawModifierStrings {
            title,
            description,
            lore,
            notes,
        };
        (!result.is_empty()).then_some(result)
    }

    fn base_chain<'a>(&'a self, lower: &'a str) -> Vec<&'a str> {
        let mut chain = vec![lower];
        let mut current = lower;
        for _ in 1..MAX_INHERITANCE_DEPTH {
            let Some(base) = self
                .definitions
                .get(current)
                .and_then(|definition| definition.base.as_deref())
            else {
                break;
            };
            if chain.contains(&base) {
                break;
            }
            chain.push(base);
            current = base;
        }
        chain
    }

    fn ability_strings_direct(&self, prefix: &str) -> RawAbilityStrings<'_> {
        let (title, description, lore, notes) = self.basic_strings(prefix);
        let scepter_description = self
            .nonblank(&format!("{prefix}_scepter_description"))
            .or_else(|| self.nonblank(&format!("{prefix}_aghanim_description")));
        let shard_description = self.nonblank(&format!("{prefix}_shard_description"));
        let facet_descriptions = self
            .suffixes(format!("{prefix}_facet_"))
            .filter(|(_, value)| !value.trim().is_empty())
            .collect();
        RawAbilityStrings {
            title,
            description,
            lore,
            scepter_description,
            shard_description,
            facet_descriptions,
            notes,
            value_labels: BTreeMap::new(),
        }
    }

    fn basic_strings(
        &self,
        prefix: &str,
    ) -> (Option<&str>, Option<&str>, Option<&str>, Vec<RawNote<'_>>) {
        let mut notes: Vec<RawNote<'_>> = self
            .suffixes(format!("{prefix}_note"))
            .filter_map(|(index, text)| {
                Some(RawNote {
                    number: index.parse().ok()?,
                    text,
                })
            })
            .collect();
        notes.sort_by_key(|note| note.number);
        let title = self
            .nonblank(prefix)
            .or_else(|| self.nonblank(&format!("{prefix}{NAME_FORM}")));
        let description = self.nonblank(&format!("{prefix}_description"));
        let lore = self.nonblank(&format!("{prefix}_lore"));
        (title, description, lore, notes)
    }

    fn nonblank(&self, key: &str) -> Option<&str> {
        self.localization
            .get(key)
            .map(String::as_str)
            .filter(|text| !text.trim().is_empty())
    }

    fn suffixes<'a>(&'a self, prefix: String) -> impl Iterator<Item = (&'a str, &'a str)> + 'a {
        let start = prefix.clone();
        self.localization
            .range(start..)
            .map_while(move |(key, value)| Some((key.strip_prefix(&prefix)?, value.as_str())))
    }
}

fn read_script(
    tree: &Kv,
    definitions: &mut BTreeMap<String, RawDefinition>,
    heroes: &mut BTreeMap<String, Hero>,
) {
    read_definitions(tree.get("DOTAAbilities"), definitions);
    for (name, node) in tree.children_of("DOTAHeroes") {
        if !name.starts_with("npc_dota_hero_") || node.block().is_none() {
            continue;
        }
        let ability_defs = node.get("AbilityDefinitions");
        read_definitions(ability_defs, definitions);
        heroes
            .entry(name.clone())
            .or_insert_with(|| read_hero(node, ability_defs));
    }
}

fn read_definitions(tree: Option<&Kv>, out: &mut BTreeMap<String, RawDefinition>) {
    for (name, node) in tree.map_or(&[][..], Kv::children) {
        if let Some(block) = node.block() {
            out.entry(name.to_ascii_lowercase())
                .or_insert_with(|| RawDefinition {
                    base: node
                        .nonempty("_base")
                        .or_else(|| node.nonempty("BaseClass"))
                        .map(str::to_ascii_lowercase),
                    fields: block
                        .iter()
                        .filter_map(|(key, value)| {
                            Some((key.clone(), value.as_str()?.trim().to_owned()))
                        })
                        .collect(),
                    values: read_raw_values(node),
                });
        }
    }
}

fn read_raw_values(node: &Kv) -> BTreeMap<String, RawAbilityValue> {
    let mut values = BTreeMap::new();
    for (key, value) in node.children() {
        if key.starts_with("Ability")
            || matches!(
                key.as_str(),
                "ItemCost" | "MaxLevel" | "LevelsBetweenUpgrades" | "RequiredLevel"
            )
        {
            let value = RawAbilityValue::parse(value);
            if !value.levels.is_empty() {
                values.insert(key.to_ascii_lowercase(), value);
            }
        }
    }
    for (_, group) in node.children_of("AbilitySpecial") {
        for (name, value) in group.children() {
            let value = RawAbilityValue::parse(value);
            if !value.levels.is_empty() && !name.starts_with("LinkedSpecialBonus") {
                values.insert(name.to_ascii_lowercase(), value);
            }
        }
    }
    for (key, value) in node.children_of("AbilityValues") {
        let parsed = RawAbilityValue::parse(value);
        let key = key.to_ascii_lowercase();
        if parsed.levels.is_empty()
            && let Some(existing) = values.get_mut(&key)
        {
            existing.attributes = parsed.attributes;
            existing.conditional = parsed.conditional;
            existing.refresh_derived();
        } else {
            values.insert(key, parsed);
        }
    }
    values
}

fn resolve_definitions(
    raw: &BTreeMap<String, RawDefinition>,
    budget: &mut Budget,
) -> Result<BTreeMap<String, AbilityDefinition>> {
    let mut resolved = BTreeMap::new();
    for (name, own) in raw {
        let mut chain = Vec::new();
        let mut current = name.as_str();
        for _ in 0..MAX_INHERITANCE_DEPTH {
            let Some(def) = raw.get(current) else {
                break;
            };
            if chain.iter().any(|(seen, _)| *seen == current) {
                break;
            }
            chain.push((current, def));
            let Some(base) = def.base.as_deref() else {
                break;
            };
            current = base;
        }
        let mut fields = BTreeMap::new();
        let mut values: BTreeMap<String, RawAbilityValue> = BTreeMap::new();
        for (_, def) in chain.iter().rev() {
            for (k, v) in &def.fields {
                budget.charge_slots::<(String, String)>(1)?;
                budget.charge_string(k.len())?;
                budget.charge_string(v.len())?;
                fields.insert(k.clone(), v.clone());
            }
            for (k, v) in &def.values {
                budget.charge_slots::<(String, RawAbilityValue)>(1)?;
                budget.charge_string(k.len())?;
                let slot = values.entry(k.clone()).or_default();
                inherit_value(slot, v, budget)?;
            }
        }
        let tags = AbilityTags::from_fields(&fields);
        resolved.insert(
            name.clone(),
            AbilityDefinition {
                base: own.base.clone(),
                fields,
                tags,
                values,
            },
        );
    }
    Ok(resolved)
}

fn inherit_value(
    inherited: &mut RawAbilityValue,
    current: &RawAbilityValue,
    budget: &mut Budget,
) -> Result<()> {
    if !current.levels.is_empty() {
        budget.charge_slots::<f64>(current.levels.len())?;
        inherited.levels.clone_from(&current.levels);
    }
    for (key, value) in &current.conditional {
        budget.charge_slots::<(String, RawAbilityValue)>(1)?;
        budget.charge_string(key.len())?;
        inherit_value(
            inherited.conditional.entry(key.clone()).or_default(),
            value,
            budget,
        )?;
    }
    let mut attributes = HashMap::new();
    for (index, (name, _)) in inherited.attributes.iter().enumerate() {
        attributes.entry(name.clone()).or_insert(index);
    }
    for (name, value) in &current.attributes {
        budget.charge_string(value.len())?;
        let index = match attributes.get(name) {
            Some(&idx) => idx,
            None => {
                budget.charge_slots::<(String, String)>(1)?;
                budget.charge_string(name.len())?;
                let idx = inherited.attributes.len();
                inherited.attributes.push((name.clone(), String::new()));
                attributes.insert(name.clone(), idx);
                idx
            }
        };
        inherited.attributes[index].1.clone_from(value);
    }
    inherited.refresh_derived();
    Ok(())
}

fn parse_modifier(key: &str, raw: &str) -> Option<ValueModifier> {
    let parsed: Vec<(ModifierOp, f64)> = raw
        .split_ascii_whitespace()
        .map(parse_modifier_token)
        .collect::<Option<_>>()?;
    if parsed.is_empty() {
        return None;
    }
    let first_op = parsed[0].0;
    let (op, values) = if parsed.iter().all(|&(op, _)| op == first_op) {
        (first_op, parsed.into_iter().map(|(_, v)| v).collect())
    } else if parsed
        .iter()
        .all(|&(op, _)| matches!(op, ModifierOp::Add | ModifierOp::Sub))
    {
        (
            ModifierOp::Add,
            parsed
                .into_iter()
                .map(|(op, v)| if op == ModifierOp::Sub { -v } else { v })
                .collect(),
        )
    } else if parsed
        .iter()
        .all(|&(op, _)| matches!(op, ModifierOp::PercentAdd | ModifierOp::PercentSub))
    {
        (
            ModifierOp::PercentAdd,
            parsed
                .into_iter()
                .map(|(op, v)| if op == ModifierOp::PercentSub { -v } else { v })
                .collect(),
        )
    } else {
        (first_op, parsed.into_iter().map(|(_, v)| v).collect())
    };
    Some(ValueModifier {
        key: key.to_owned(),
        source: ModifierSource::parse(key),
        op,
        values,
    })
}

fn parse_modifier_token(token: &str) -> Option<(ModifierOp, f64)> {
    if let Some(rest) = token.strip_prefix('=') {
        return Some((ModifierOp::Set, finite(rest)?));
    }
    if let Some(rest) = token.strip_prefix(['x', '*']) {
        return Some((ModifierOp::Mul, finite(rest)?));
    }
    if let Some(number) = token.strip_suffix('%') {
        if let Some(magnitude) = number.strip_prefix('-') {
            return Some((ModifierOp::PercentSub, finite(magnitude)?));
        }
        return Some((ModifierOp::PercentAdd, finite(number)?));
    }
    if let Some(magnitude) = token.strip_prefix('-') {
        return Some((ModifierOp::Sub, finite(magnitude)?));
    }
    Some((ModifierOp::Add, finite(token)?))
}

fn finite(raw: &str) -> Option<f64> {
    let value = raw.parse::<f64>().ok()?;
    value.is_finite().then_some(value)
}

fn levels(raw: Option<&str>) -> Vec<f64> {
    raw.unwrap_or_default()
        .split_ascii_whitespace()
        .map(finite)
        .collect::<Option<_>>()
        .unwrap_or_default()
}

fn flags(raw: Option<&str>) -> Vec<String> {
    raw.unwrap_or_default()
        .split('|')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .collect()
}

fn read_hero(node: &Kv, definitions: Option<&Kv>) -> Hero {
    let slots = node
        .children()
        .iter()
        .filter_map(|(key, value)| {
            let number = key.strip_prefix("Ability")?.parse().ok()?;
            let value = value.as_str()?.trim();
            (!value.is_empty()).then(|| (number, value.to_owned()))
        })
        .collect();
    let definitions = definitions
        .map_or(&[][..], Kv::children)
        .iter()
        .filter(|(_, node)| node.block().is_some())
        .map(|(name, _)| name.clone())
        .collect();
    let facets = node
        .children_of("Facets")
        .iter()
        .filter(|(_, node)| node.block().is_some())
        .map(|(name, node)| read_facet(name, node))
        .collect();
    Hero {
        enabled: node.flag("Enabled"),
        slots,
        definitions,
        facets,
    }
}

fn read_facet(name: &str, node: &Kv) -> Facet {
    Facet {
        name: name.to_owned(),
        deprecated: node.flag("Deprecated"),
        icon: node.nonempty("Icon").map(str::to_owned),
        color: node.nonempty("Color").map(str::to_owned),
        gradient: node
            .nonempty("GradientID")
            .and_then(|value| value.parse().ok()),
        abilities: node
            .children_of("Abilities")
            .iter()
            .filter_map(|(_, ability)| {
                Some(FacetAbility {
                    name: ability.nonempty("AbilityName")?.to_owned(),
                    replaces: ability.nonempty("ReplaceAbility").map(str::to_owned),
                    auto_level: ability.nonempty("AutoLevelAbility").map(Kv::is_truthy),
                })
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_raw_definitions_tags_modifiers_and_unrendered_strings() {
        let localization = br#"
        "DOTA_Tooltip_ability_spell" "Innate"
        "DOTA_Tooltip_ability_spell_description" "Deals <b>%damage%</b> damage."
        "DOTA_Tooltip_ability_spell_damage" "+$damage"
        "DOTA_Tooltip_ability_spell_note10" "Later"
        "DOTA_Tooltip_ability_spell_note2" "Earlier"
        "DOTA_Tooltip_ability_spell_scepter_description" "Deals %damage% damage."
        "DOTA_Tooltip_ability_spell_shard_description" "Cooldown: %AbilityCooldown%s."
        "DOTA_Tooltip_ability_special_bonus_example" "-{s:bonus_AbilityCooldown}s cooldown"
        "DOTA_Ability_Variable_damage" "Damage"
        "#;
        let hero = br#""DOTAHeroes" { "npc_dota_hero_example" {
            "Enabled" "1" "Ability7" "spell"
            "Facets" { "example_facet" { "Deprecated" "True" "GradientID" "1" } }
            "AbilityDefinitions" {
                "spell" {
                    "Innate" "1"
                    "AbilityCooldown" "10 8"
                    "AbilityUnitDamageType" "DAMAGE_TYPE_PURE"
                    "SpellDispellableType" "SPELL_DISPELLABLE_YES_STRONG"
                    "SpellImmunityType" "SPELL_IMMUNITY_ENEMIES_YES"
                    "AbilityValues" {
                        "damage" {
                            "value" "50 80"
                            "CalculateSpellDamageTooltip" "1"
                            "DamageTypeTooltip" "DAMAGE_TYPE_MAGICAL"
                            "affected_by_aoe_increase" "1"
                            "affected_by_curio_bonus" "1"
                            "special_bonus_scepter_2" "+50%"
                            "special_bonus_shard" "=100"
                            "special_bonus_facet_example_facet" "x1.5"
                        }
                        "AbilityCooldown" {
                            "special_bonus_example" "-2"
                            "special_bonus_shard" "-1"
                            "RequiresScepter" "1"
                            "RequiresShard" "1"
                            "hero_levelup" "+0.05"
                            "levelup_interval" "3"
                        }
                    }
                    "ScepterUpgradeID" "2"
                }
                "special_bonus_example" { "BaseClass" "special_bonus_base" }
            }
        } }"#;

        let data = TooltipData::read(localization, b"", &[hero]).unwrap();
        let hero = data.hero("npc_dota_hero_example").unwrap();
        assert!(hero.enabled && hero.facets[0].deprecated);
        assert_eq!(hero.slots[&7], "spell");

        let spell = data.definition("spell").unwrap();
        assert!(spell.tags.innate);
        assert_eq!(spell.tags.dispel, Some(Dispel::Strong));
        assert_eq!(spell.tags.debuff_immunity, Some(DebuffImmunity::Pierces));
        assert_eq!(spell.tags.damage_type, Some(DamageType::Pure));
        assert_eq!(spell.tags.scepter_variant, Some(2));

        let damage = spell.value("damage").unwrap();
        assert_eq!(damage.levels, [50.0, 80.0]);
        assert!(damage.spell_amp);
        assert_eq!(damage.damage_type, Some(DamageType::Magical));
        assert!(damage.aoe_affected);
        assert!(damage.curio_affected);
        assert_eq!(damage.levelup_interval, 1);
        assert_eq!(damage.hero_levelup, None);
        assert_eq!(
            damage.modifiers,
            vec![
                ValueModifier {
                    key: "special_bonus_scepter_2".into(),
                    source: ModifierSource::Scepter(Some(2)),
                    op: ModifierOp::PercentAdd,
                    values: vec![50.0],
                },
                ValueModifier {
                    key: "special_bonus_shard".into(),
                    source: ModifierSource::Shard(None),
                    op: ModifierOp::Set,
                    values: vec![100.0],
                },
                ValueModifier {
                    key: "special_bonus_facet_example_facet".into(),
                    source: ModifierSource::Facet("example_facet".into()),
                    op: ModifierOp::Mul,
                    values: vec![1.5],
                },
            ]
        );

        let cooldown = spell.value("AbilityCooldown").unwrap();
        assert_eq!(cooldown.levels, [10.0, 8.0]);
        assert!(cooldown.requires_scepter);
        assert!(cooldown.requires_shard);
        assert_eq!(cooldown.hero_levelup, Some(0.05));
        assert_eq!(cooldown.levelup_interval, 3);
        assert_eq!(
            cooldown.modifiers[0],
            ValueModifier {
                key: "special_bonus_example".into(),
                source: ModifierSource::Talent("special_bonus_example".into()),
                op: ModifierOp::Sub,
                values: vec![2.0],
            }
        );

        let strings = data.ability_strings("spell").unwrap();
        assert_eq!(strings.title, Some("Innate"));
        // Verbatim unrendered markup & placeholder tokens.
        assert_eq!(strings.description, Some("Deals <b>%damage%</b> damage."));
        assert_eq!(strings.value_labels.get("damage"), Some(&"+$damage"));
        assert_eq!(data.variable_label("damage"), Some("Damage"));
        assert_eq!(
            strings.notes,
            vec![
                RawNote {
                    number: 2,
                    text: "Earlier"
                },
                RawNote {
                    number: 10,
                    text: "Later"
                },
            ]
        );
        assert_eq!(strings.scepter_description, Some("Deals %damage% damage."));
        assert_eq!(
            strings.shard_description,
            Some("Cooldown: %AbilityCooldown%s.")
        );
    }

    #[test]
    fn inherits_base_fields_values_conditional_blocks_and_strings() {
        let localization = br#"
        "DOTA_Tooltip_ability_base" "Base"
        "DOTA_Tooltip_ability_base_damage" "DAMAGE:"
        "DOTA_Tooltip_ability_parent" "Parent"
        "DOTA_Tooltip_facet_example" "Example"
        "DOTA_Tooltip_facet_example_description" "Gains {s:bonus_damage}% damage."
        "DOTA_Tooltip_modifier_buff" "Buff"
        "DOTA_Tooltip_modifier_buff_description" "Active %dMODIFIER_PROPERTY_TOOLTIP%."
        "#;
        let hero = br#""DOTAHeroes" { "npc_dota_hero_example" {
            "Ability1" "leaf"
            "Facets" { "example" { "Abilities" { "Ability1" { "AbilityName" "leaf" } } } }
            "AbilityDefinitions" {
                "base" { "AbilitySpecial" { "01" { "var_type" "FIELD_INTEGER" "damage" "10 20" } } }
                "parent" { "_base" "base" }
                "leaf" { "_base" "parent" "AbilityValues" {
                    "damage" { "special_bonus_facet_example" { "value" "15" "special_bonus_friendly" "+5" } }
                    "growth" { "hero_levelup" "1" "levelup_interval" "0" }
                } }
            }
        } }"#;
        let data = TooltipData::read(localization, b"", &[hero]).unwrap();
        let leaf = data.definition("leaf").unwrap();
        let damage = leaf.value("damage").unwrap();
        assert_eq!(damage.levels, [10.0, 20.0]);
        let nested = &damage.conditional["special_bonus_facet_example"];
        assert_eq!(nested.levels, [15.0]);
        assert_eq!(nested.modifiers[0].op, ModifierOp::Add);
        assert_eq!(nested.modifiers[0].values, [5.0]);

        let growth = leaf.value("growth").unwrap();
        assert!(growth.levels.is_empty());
        assert_eq!(growth.hero_levelup, Some(1.0));
        assert_eq!(growth.levelup_interval, 1);

        let strings = data.ability_strings("leaf").unwrap();
        assert_eq!(strings.title, Some("Parent"));
        assert_eq!(strings.value_labels.get("damage"), Some(&"DAMAGE:"));

        let facet = data.facet_strings("example").unwrap();
        assert_eq!(facet.title, Some("Example"));
        assert_eq!(facet.description, Some("Gains {s:bonus_damage}% damage."));

        let modifier = data.modifier_strings("modifier_buff").unwrap();
        assert_eq!(modifier.title, Some("Buff"));
        assert_eq!(
            modifier.description,
            Some("Active %dMODIFIER_PROPERTY_TOOLTIP%.")
        );
    }

    #[test]
    fn supports_n_form_title_fallback_and_utf16_localization() {
        let utf16: Vec<u8> = [0xff, 0xfe]
            .into_iter()
            .chain(
                concat!(
                    "\"DOTA_Tooltip_ability_item_stone:n\" \"Stone\"\n",
                    "\"DOTA_Tooltip_ability_item_both\" \"Plain\"\n",
                    "\"DOTA_Tooltip_ability_item_both:n\" \"Form\"\n",
                )
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
            )
            .collect();
        let data = TooltipData::read(&utf16, b"", &[]).unwrap();
        assert_eq!(
            data.ability_strings("item_stone").unwrap().title,
            Some("Stone")
        );
        assert_eq!(
            data.ability_strings("item_both").unwrap().title,
            Some("Plain")
        );
        assert!(data.ability_strings("item_missing").is_none());
    }

    #[test]
    fn inherited_attributes_keep_order_and_first_duplicate_precedence() {
        let value = |rows: &[(&str, &str)]| RawAbilityValue {
            attributes: rows
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            ..RawAbilityValue::default()
        };
        let mut budget = Budget::named("test");
        let mut inherited = value(&[("a", "old"), ("a", "duplicate"), ("b", "keep")]);
        let current = value(&[("a", "new"), ("c", "first"), ("c", "last")]);
        inherit_value(&mut inherited, &current, &mut budget).unwrap();
        assert_eq!(
            inherited.attributes,
            value(&[
                ("a", "new"),
                ("a", "duplicate"),
                ("b", "keep"),
                ("c", "last")
            ])
            .attributes
        );
        let before = inherited.clone();
        inherit_value(&mut inherited, &RawAbilityValue::default(), &mut budget).unwrap();
        assert_eq!(inherited, before);
    }

    #[test]
    fn mixed_sign_and_percent_sub_modifiers_parse_losslessly() {
        let sub_pct = parse_modifier("special_bonus_scepter", "-25%").unwrap();
        assert_eq!(sub_pct.op, ModifierOp::PercentSub);
        assert_eq!(sub_pct.values, [25.0]);

        let mixed = parse_modifier("special_bonus_x", "-5 +10").unwrap();
        assert_eq!(mixed.op, ModifierOp::Add);
        assert_eq!(mixed.values, [-5.0, 10.0]);

        let mixed_pct = parse_modifier("special_bonus_x", "-10% +20%").unwrap();
        assert_eq!(mixed_pct.op, ModifierOp::PercentAdd);
        assert_eq!(mixed_pct.values, [-10.0, 20.0]);
    }
}
