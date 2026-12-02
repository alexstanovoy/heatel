//! Dota's sound mixer definitions (`scripts/soundmixers.txt`): the mix groups a sound belongs to
//! by its file's path, the levels each mix gives them, and the layers that change those levels
//! while another group sounds (the announcer ducking the world).

use crate::budget::Budget;
use crate::coords::max_ordered;
use crate::error::{Result, malformed};
use crate::kv3::{Value, parse_text_in};

/// Most mix groups, mixes, levels in one and layers a file holds.
const MAX_GROUPS: usize = 256;
const MAX_MIXES: usize = 16;
const MAX_LAYERS: usize = 64;
const MAX_TRIGGERS: usize = 16;

/// A mix group: the sounds whose path holds `path_substring` (and whose entity class holds
/// `class_substring`) belong to it. The first group of the file that matches wins: the `Creeps`
/// group (`creep/shared`, priority 40) comes before `Weapons` (`weapons`, 50) in Valve's file
/// and would never be reached by the sounds in `weapons/creep/shared/` if priority decided.
/// `priority` is kept for what the file means it for.
#[derive(Debug, Clone, PartialEq)]
pub struct MixGroup {
    /// The name.
    pub name: String,
    /// The text a sound file path must hold.
    pub path_substring: String,
    /// The text the sound source's class must hold.
    pub class_substring: String,
    /// The lowest sound level (dB) a sound must have to belong, if the group states one.
    pub sound_level_min: Option<f32>,
    /// The group's priority, as the file states it.
    pub priority: i32,
    /// Whether other groups may duck it.
    pub is_ducked: bool,
    /// Whether it ducks others.
    pub causes_ducking: bool,
    /// The percent it is ducked to.
    pub duck_to_percent: f32,
    /// The threshold at which it ducks.
    pub ducker_threshold: f32,
}

/// What a mix or a layer does to one group.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupLevel {
    /// The group it applies to.
    pub group: String,
    /// The volume multiplier.
    pub volume: f32,
    /// The sound level multiplier, which scales the level distance falls off by.
    pub level: f32,
    /// How far it is muted, 0 to 1.
    pub mute: f32,
}

/// A mix: a name and the level of each group.
#[derive(Debug, Clone, PartialEq)]
pub struct Mix {
    /// The name.
    pub name: String,
    /// The level of each group.
    pub levels: Vec<GroupLevel>,
}

/// What switches a layer on: the volume of the `trigger` group passing `threshold`.
#[derive(Debug, Clone, PartialEq)]
pub struct LayerTrigger {
    /// The trigger group.
    pub trigger: String,
    /// The volume the trigger group must pass.
    pub threshold: f32,
    /// The mix amount.
    pub amount: f32,
    /// Seconds to reach full effect, and to let go of it.
    pub attack: f32,
    /// Seconds to let go.
    pub release: f32,
}

/// A layer: the levels it sets while one of its triggers holds.
#[derive(Debug, Clone, PartialEq)]
pub struct MixLayer {
    /// The name.
    pub name: String,
    /// The level of each group.
    pub levels: Vec<GroupLevel>,
    /// What switches it on.
    pub triggers: Vec<LayerTrigger>,
}

/// The whole of a mixer file.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SoundMixer {
    /// The mix groups, in file order.
    pub groups: Vec<MixGroup>,
    /// The mixes.
    pub mixes: Vec<Mix>,
    /// The layers.
    pub layers: Vec<MixLayer>,
}

impl SoundMixer {
    /// The group a sound belongs to: the first group of the file whose path substring the
    /// sound's `path` holds, whose class substring `class` holds, and whose lowest level
    /// `sound_level` reaches. A group with an empty substring matches anything.
    pub fn group_of(&self, path: &str, class: &str, sound_level: f32) -> Option<&MixGroup> {
        self.groups.iter().find(|group| {
            path.contains(&group.path_substring)
                && class.contains(&group.class_substring)
                && group.sound_level_min.is_none_or(|min| sound_level >= min)
        })
    }
}

/// Reads `scripts/soundmixers.txt` within `budget` (both KV3 and legacy Source 1 tabular text
/// formats). Counts are bounded, and a number that is not finite refuses the file. The mixer
/// copies texts of the parsed document, each once at most, so what the parse took is charged again
/// before it is built.
pub fn read_sound_mixer(bytes: &[u8], budget: &mut Budget) -> Result<SoundMixer> {
    if is_legacy_mixer_text(bytes) {
        return read_legacy_mixer(bytes, budget);
    }
    let before = budget.spent();
    let document = parse_text_in(bytes, budget)?;
    budget.charge(budget.spent() - before)?;
    let root = &document.root;
    if root.as_object().is_none() {
        return Err(malformed("soundmixers", "not an object"));
    }
    let groups = list(root, "MixGroups", MAX_GROUPS)?
        .iter()
        .map(group)
        .collect::<Result<Vec<_>>>()?;
    let mixes = match root.get("SoundMixers").and_then(Value::as_object) {
        Some(mixes) => {
            if mixes.len() > MAX_MIXES {
                return Err(malformed("soundmixers", "more mixes than any file has"));
            }
            mixes
                .iter()
                .map(|(name, levels)| {
                    Ok(Mix {
                        name: name.to_owned(),
                        levels: levels_of(levels)?,
                    })
                })
                .collect::<Result<Vec<_>>>()?
        }
        None => Vec::new(),
    };
    let layers = match root.get("MixLayers").and_then(Value::as_object) {
        Some(layers) => {
            if layers.len() > MAX_LAYERS {
                return Err(malformed("soundmixers", "more layers than any file has"));
            }
            layers
                .iter()
                .map(|(name, layer)| layer_of(name, layer))
                .collect::<Result<Vec<_>>>()?
        }
        None => Vec::new(),
    };
    Ok(SoundMixer {
        groups,
        mixes,
        layers,
    })
}

fn list<'a>(value: &'a Value, key: &str, most: usize) -> Result<&'a [Value]> {
    let list = value
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| malformed("soundmixers", format!("no {key} list")))?;
    if list.len() > most {
        return Err(malformed(
            "soundmixers",
            format!("more {key} than any file has"),
        ));
    }
    Ok(list)
}

fn number(value: &Value, key: &str, default: f32) -> Result<f32> {
    match value.get(key) {
        None => Ok(default),
        Some(v) => match v.as_f64() {
            Some(n) if n.is_finite() && (n as f32).is_finite() => Ok(n as f32),
            Some(n) if n.is_finite() => Err(malformed(
                "soundmixers",
                format!("{key} does not fit a number"),
            )),
            _ => Err(malformed("soundmixers", format!("{key} is not a number"))),
        },
    }
}

fn group(v: &Value) -> Result<MixGroup> {
    if v.as_object().is_none() {
        return Err(malformed("soundmixers", "a mix group is not an object"));
    }
    let name = v.str_field("name").unwrap_or_default().to_owned();
    if name.is_empty() {
        return Err(malformed("soundmixers", "a mix group has no name"));
    }
    Ok(MixGroup {
        name,
        path_substring: v.str_field("path_substring").unwrap_or_default().to_owned(),
        class_substring: v
            .str_field("class_substring")
            .unwrap_or_default()
            .to_owned(),
        sound_level_min: v
            .get("sndlvl_min")
            .map(|_| number(v, "sndlvl_min", 0.0))
            .transpose()?,
        priority: number(v, "priority", 0.0)? as i32,
        is_ducked: number(v, "is_ducked", 0.0)? != 0.0,
        causes_ducking: number(v, "causes_ducking", 0.0)? != 0.0,
        duck_to_percent: number(v, "duck_to_percent", 100.0)?,
        ducker_threshold: number(v, "ducker_threshold", 0.0)?,
    })
}

fn levels_of(value: &Value) -> Result<Vec<GroupLevel>> {
    let list = value
        .as_array()
        .ok_or_else(|| malformed("soundmixers", "levels are not a list"))?;
    if list.len() > MAX_GROUPS {
        return Err(malformed("soundmixers", "more levels than any file has"));
    }
    list.iter()
        .map(|v| {
            if v.as_object().is_none() {
                return Err(malformed("soundmixers", "a level is not an object"));
            }
            Ok(GroupLevel {
                group: v.str_field("mixgroup").unwrap_or_default().to_owned(),
                volume: number(v, "vol", 1.0)?,
                level: number(v, "lvl", 1.0)?,
                mute: number(v, "mute", 0.0)?,
            })
        })
        .collect()
}

fn layer_of(name: &str, v: &Value) -> Result<MixLayer> {
    if v.as_object().is_none() {
        return Err(malformed("soundmixers", "a layer is not an object"));
    }
    let triggers = list(v, "Triggers", MAX_TRIGGERS)?
        .iter()
        .map(|t| {
            if t.as_object().is_none() {
                return Err(malformed("soundmixers", "a trigger is not an object"));
            }
            Ok(LayerTrigger {
                trigger: t.str_field("trigger").unwrap_or_default().to_owned(),
                threshold: number(t, "threshold", 0.0)?,
                amount: number(t, "mixamount", 1.0)?,
                attack: max_ordered(number(t, "attack", 0.0)?, 0.0),
                release: max_ordered(number(t, "release", 0.0)?, 0.0),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(MixLayer {
        name: name.to_owned(),
        levels: v
            .get("Mixers")
            .map(levels_of)
            .transpose()?
            .unwrap_or_default(),
        triggers,
    })
}

/// Whether `bytes` begins with a legacy Source 1 section header (e.g. `"MixGroups"`) rather than
/// a KV3 `<!-- kv3 ... -->` header or `{ ... }` object.
fn is_legacy_mixer_text(bytes: &[u8]) -> bool {
    let Ok(text) = crate::keyvalues::text(bytes) else {
        return false;
    };
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        return !trimmed.starts_with("<!--") && !trimmed.starts_with('{');
    }
    false
}

fn read_legacy_mixer(bytes: &[u8], budget: &mut Budget) -> Result<SoundMixer> {
    let text = crate::keyvalues::text(bytes)?;
    budget.charge(text.len())?;

    let mut groups: Vec<MixGroup> = Vec::new();
    let mut mixes: Vec<Mix> = Vec::new();
    let mut layers: Vec<MixLayer> = Vec::new();

    enum Section {
        None,
        MixGroups,
        SoundMixers,
        MixLayers,
        LayerTriggers,
        Skip,
    }

    let mut section = Section::None;
    let mut pending_header: Option<&str> = None;
    let mut depth: usize = 0;

    for raw_line in text.lines() {
        let tokens = tokenize_legacy_line(raw_line, budget)?;
        if tokens.is_empty() {
            continue;
        }
        let mut idx = 0usize;
        while idx < tokens.len() {
            match tokens[idx] {
                "{" => {
                    if depth == 0 {
                        section = match pending_header.take() {
                            Some(s) if s.eq_ignore_ascii_case("MixGroups") => Section::MixGroups,
                            Some(s) if s.eq_ignore_ascii_case("SoundMixers") => {
                                Section::SoundMixers
                            }
                            Some(s) if s.eq_ignore_ascii_case("MixLayers") => Section::MixLayers,
                            Some(s) if s.eq_ignore_ascii_case("LayerTriggers") => {
                                Section::LayerTriggers
                            }
                            _ => Section::Skip,
                        };
                    } else if depth == 1 {
                        let name = pending_header.take().unwrap_or_default();
                        match section {
                            Section::SoundMixers => {
                                if mixes.len() >= MAX_MIXES {
                                    return Err(malformed(
                                        "soundmixers",
                                        "more mixes than any file has",
                                    ));
                                }
                                budget.slots::<Mix>(1)?;
                                mixes.push(Mix {
                                    name: budget.copy(name)?,
                                    levels: Vec::new(),
                                });
                            }
                            Section::MixLayers => {
                                if layers.len() >= MAX_LAYERS {
                                    return Err(malformed(
                                        "soundmixers",
                                        "more layers than any file has",
                                    ));
                                }
                                budget.slots::<MixLayer>(1)?;
                                layers.push(MixLayer {
                                    name: budget.copy(name)?,
                                    levels: Vec::new(),
                                    triggers: Vec::new(),
                                });
                            }
                            _ => {}
                        }
                    }
                    depth += 1;
                    idx += 1;
                }
                "}" => {
                    if depth == 0 {
                        return Err(malformed("soundmixers", "unexpected closing brace"));
                    }
                    depth -= 1;
                    pending_header = None;
                    if depth == 0 {
                        section = Section::None;
                    }
                    idx += 1;
                }
                _ => {
                    let row = &tokens[idx..];
                    if depth == 0
                        || (depth == 1
                            && matches!(section, Section::SoundMixers | Section::MixLayers))
                    {
                        pending_header = Some(legacy_value(row[0]));
                        idx += 1;
                        continue;
                    }
                    // Consume the rest of this line as a tabular row (stop before any inline brace).
                    let end = row
                        .iter()
                        .position(|token| matches!(*token, "{" | "}"))
                        .unwrap_or(row.len());
                    let cols = &row[..end];
                    match (depth, &section) {
                        (1, Section::MixGroups) => {
                            if cols.len() < 11 {
                                return Err(malformed("soundmixers", "incomplete MixGroups row"));
                            }
                            if groups.len() >= MAX_GROUPS {
                                return Err(malformed(
                                    "soundmixers",
                                    "more MixGroups than any file has",
                                ));
                            }
                            if legacy_value(cols[0]).is_empty() {
                                return Err(malformed("soundmixers", "a mix group has no name"));
                            }
                            budget.slots::<MixGroup>(1)?;
                            groups.push(MixGroup {
                                name: budget.copy(legacy_value(cols[0]))?,
                                path_substring: budget.copy(legacy_value(cols[1]))?,
                                class_substring: budget.copy(legacy_value(cols[2]))?,
                                sound_level_min: if legacy_value(cols[4]).is_empty() {
                                    None
                                } else {
                                    Some(parse_legacy_f32(cols[4], "sndlvl_min")?)
                                },
                                priority: parse_legacy_f32(cols[6], "priority")? as i32,
                                is_ducked: parse_legacy_f32(cols[7], "is_ducked")? != 0.0,
                                causes_ducking: parse_legacy_f32(cols[8], "causes_ducking")? != 0.0,
                                duck_to_percent: parse_legacy_f32(cols[9], "duck_to_percent")?,
                                ducker_threshold: parse_legacy_f32(cols[10], "ducker_threshold")?,
                            });
                        }
                        (2, Section::SoundMixers) => {
                            let Some(mix) = mixes.last_mut() else {
                                return Err(malformed("soundmixers", "level outside mix"));
                            };
                            if mix.levels.len() >= MAX_GROUPS {
                                return Err(malformed(
                                    "soundmixers",
                                    "more levels than any file has",
                                ));
                            }
                            mix.levels.push(parse_legacy_level(cols, budget)?);
                        }
                        (2, Section::MixLayers) => {
                            let Some(layer) = layers.last_mut() else {
                                return Err(malformed("soundmixers", "level outside layer"));
                            };
                            if layer.levels.len() >= MAX_GROUPS {
                                return Err(malformed(
                                    "soundmixers",
                                    "more levels than any file has",
                                ));
                            }
                            layer.levels.push(parse_legacy_level(cols, budget)?);
                        }
                        (1, Section::LayerTriggers) => {
                            if cols.len() < 6 {
                                return Err(malformed(
                                    "soundmixers",
                                    "incomplete LayerTriggers row",
                                ));
                            }
                            if let Some(layer) = layers.iter_mut().find(|layer| {
                                layer.name.eq_ignore_ascii_case(legacy_value(cols[0]))
                            }) {
                                if layer.triggers.len() >= MAX_TRIGGERS {
                                    return Err(malformed(
                                        "soundmixers",
                                        "more Triggers than any file has",
                                    ));
                                }
                                budget.slots::<LayerTrigger>(1)?;
                                layer.triggers.push(LayerTrigger {
                                    trigger: budget.copy(legacy_value(cols[1]))?,
                                    threshold: parse_legacy_f32(cols[2], "threshold")?,
                                    amount: parse_legacy_f32(cols[3], "mixamount")?,
                                    attack: max_ordered(parse_legacy_f32(cols[4], "attack")?, 0.0),
                                    release: max_ordered(
                                        parse_legacy_f32(cols[5], "release")?,
                                        0.0,
                                    ),
                                });
                            }
                        }
                        _ => {}
                    }
                    idx += end;
                }
            }
        }
    }
    if depth != 0 {
        return Err(malformed("soundmixers", "unclosed block"));
    }
    if groups.is_empty() {
        return Err(malformed("soundmixers", "no MixGroups list"));
    }
    Ok(SoundMixer {
        groups,
        mixes,
        layers,
    })
}

fn parse_legacy_level(cols: &[&str], budget: &mut Budget) -> Result<GroupLevel> {
    if cols.len() < 2 {
        return Err(malformed("soundmixers", "incomplete level row"));
    }
    budget.slots::<GroupLevel>(1)?;
    Ok(GroupLevel {
        group: budget.copy(legacy_value(cols[0]))?,
        volume: parse_legacy_f32(cols[1], "vol")?,
        level: cols
            .get(2)
            .map_or(Ok(1.0), |v| parse_legacy_f32(v, "lvl"))?,
        mute: cols
            .get(5)
            .map_or(Ok(0.0), |v| parse_legacy_f32(v, "mute"))?,
    })
}

fn parse_legacy_f32(text: &str, key: &str) -> Result<f32> {
    let value: f64 = legacy_value(text)
        .trim()
        .parse()
        .map_err(|_| malformed("soundmixers", format!("{key} is not a number")))?;
    if !value.is_finite() {
        return Err(malformed("soundmixers", format!("{key} is not a number")));
    }
    let narrowed = value as f32;
    if !narrowed.is_finite() {
        return Err(malformed(
            "soundmixers",
            format!("{key} does not fit a number"),
        ));
    }
    Ok(narrowed)
}

fn legacy_value(token: &str) -> &str {
    token
        .strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .unwrap_or(token)
}

fn tokenize_legacy_line<'a>(line: &'a str, budget: &mut Budget) -> Result<Vec<&'a str>> {
    let bytes = line.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        match bytes[i] {
            b if b.is_ascii_whitespace() => {
                i += 1;
                continue;
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => break,
            b'{' | b'}' => i += 1,
            b'"' => {
                i = crate::kv1::quoted_end(bytes, i + 1)
                    .map_err(|_| malformed("soundmixers", "unterminated string"))?
                    + 1;
            }
            _ => {
                while i < bytes.len()
                    && !bytes[i].is_ascii_whitespace()
                    && !matches!(bytes[i], b'{' | b'}' | b'"')
                    && !(bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'/'))
                {
                    i += 1;
                }
            }
        }
        if tokens.len() == tokens.capacity() {
            let growth = tokens.len().max(4);
            budget.slots::<&str>(growth)?;
            tokens.reserve_exact(growth);
        }
        tokens.push(&line[start..i]);
    }
    Ok(tokens)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_mixer_charges_tokens_in_skipped_sections() {
        let ignored = r#""" "#.repeat(2048);
        let input =
            format!("Unused {{\n{ignored}\n}}\nMixGroups {{\nall fx class ch 1 2 3 0 0 20 50\n}}");
        let error =
            read_sound_mixer(input.as_bytes(), &mut Budget::new(input.len() + 512)).unwrap_err();
        assert!(error.to_string().contains("bytes more than it may"));
    }

    #[test]
    fn legacy_mixer_keeps_quoted_braces_as_column_values() {
        let input = b"MixGroups {\nall \"{\" class ch 1 2 3 0 0 20 50\n}";
        let mixer = read_sound_mixer(input, &mut Budget::default()).unwrap();
        assert_eq!(mixer.groups[0].path_substring, "{");
    }

    const FILE: &str = r#"<!-- kv3 -->
{
  MixGroups = [
    { name = "creeps" path_substring = "creep/shared" priority = 40 },
    { name = "weapons" path_substring = "weapons" priority = 50 },
    { name = "attack" path_substring = "attack" priority = 50 },
    { name = "ui" path_substring = "ui/" priority = 60 },
    { name = "all" path_substring = "" sndlvl_min = 1 priority = 30 },
  ]
  SoundMixers = { Default_Mix = [ { mixgroup = "weapons" vol = 0.4 lvl = 1 mute = 0 } ] }
  MixLayers = {
    Announcer = {
      Mixers = [ { mixgroup = "weapons" vol = 0.7 } ]
      Triggers = [ { trigger = "ui" threshold = 0.4 mixamount = 1.0 attack = 0.3 release = 0.5 } ]
    }
  }
}"#;

    #[test]
    fn a_sound_belongs_to_the_first_group_of_the_file_that_matches() {
        let mixer = read_sound_mixer(FILE.as_bytes(), &mut crate::budget::Budget::default())
            .expect("a mixer");
        let of = |path: &str, level| mixer.group_of(path, "", level).map(|g| g.name.as_str());
        assert_eq!(of("sounds/weapons/hero/x.vsnd", 75.0), Some("weapons"));
        assert_eq!(of("sounds/weapons/attack/x.vsnd", 75.0), Some("weapons"));
        assert_eq!(of("sounds/ui/x.vsnd", 75.0), Some("ui"));
        assert_eq!(
            of("sounds/ui/weapons.vsnd", 75.0),
            Some("weapons"),
            "file order, not priority"
        );
        assert_eq!(
            of("sounds/weapons/creep/shared/a.vsnd", 75.0),
            Some("creeps"),
            "a lower priority listed first still wins"
        );
        assert_eq!(of("sounds/other/a.vsnd", 75.0), Some("all"));
        assert_eq!(
            of("sounds/other/a.vsnd", 0.0),
            None,
            "below the catch-all's level"
        );
    }

    #[test]
    fn mixes_and_layers_read_with_their_triggers() {
        let mixer = read_sound_mixer(FILE.as_bytes(), &mut crate::budget::Budget::default())
            .expect("a mixer");
        assert_eq!(mixer.mixes[0].name, "Default_Mix");
        assert_eq!(mixer.mixes[0].levels[0].volume, 0.4);
        let layer = &mixer.layers[0];
        assert_eq!(layer.levels[0].volume, 0.7);
        assert_eq!(layer.triggers[0].attack, 0.3);
        assert_eq!(layer.triggers[0].release, 0.5);
    }

    #[test]
    fn trigger_durations_floor_negative_zero_to_positive_zero() {
        let input = FILE
            .replace("attack = 0.3", "attack = -0.0")
            .replace("release = 0.5", "release = -0.0");
        let mixer = read_sound_mixer(input.as_bytes(), &mut Budget::default()).unwrap();
        let trigger = &mixer.layers[0].triggers[0];
        assert_eq!(
            [trigger.attack.to_bits(), trigger.release.to_bits()],
            [0; 2]
        );
    }

    #[test]
    fn a_volume_that_is_not_a_number_refuses_the_file() {
        let bad = FILE.replace("vol = 0.4", "vol = \"loud\"");
        let err =
            read_sound_mixer(bad.as_bytes(), &mut crate::budget::Budget::default()).unwrap_err();
        assert!(err.to_string().contains("vol is not a number"), "{err}");
    }

    #[test]
    fn a_volume_too_large_for_a_number_refuses_the_file_naming_the_field() {
        let bad = FILE.replace("vol = 0.4", "vol = 1e300");
        let err =
            read_sound_mixer(bad.as_bytes(), &mut crate::budget::Budget::default()).unwrap_err();
        assert!(
            err.to_string().contains("vol does not fit a number"),
            "{err}"
        );
    }

    #[test]
    fn more_groups_than_any_file_has_refuse_the_file() {
        let many = format!(
            "{{ MixGroups = [ {} ] }}",
            "{ name = \"g\" } ".repeat(MAX_GROUPS + 1)
        );
        let err =
            read_sound_mixer(many.as_bytes(), &mut crate::budget::Budget::default()).unwrap_err();
        assert!(err.to_string().contains("more MixGroups"), "{err}");
    }

    #[test]
    fn legacy_kv1_soundmixers_reads_groups_mixes_layers_and_triggers() {
        let legacy = br#"// Source 1 mixer
"MixGroups"
{
    "VO"      "vo/" "" "" "" "" "50" "0" "1" "90" "90"
    "All"     ""    "" "" "1" "" "30" "1" "0" "80" "40"
}
"SoundMixers"
{
    "Default_Mix"
    {
        "VO"  ".6"
        "All" "1.0" "1.0" "1.0" "0.0" "0.0"
    }
}
"MixLayers"
{
    "VOIP"
    {
        "VO" 0.5 1.0 1.0 0.0 0.25
    }
}
"LayerTriggers"
{
    "Voip" "VO" "0.2" "1.0" "1.0" "3.0"
}
"#;
        let mixer = read_sound_mixer(legacy, &mut Budget::default()).unwrap();
        assert_eq!(mixer.groups.len(), 2);
        assert_eq!(mixer.groups[0].name, "VO");
        assert_eq!(mixer.groups[0].path_substring, "vo/");
        assert!(mixer.groups[0].causes_ducking);
        assert_eq!(mixer.groups[1].sound_level_min, Some(1.0));
        assert_eq!(mixer.mixes.len(), 1);
        assert_eq!(mixer.mixes[0].levels.len(), 2);
        assert!((mixer.mixes[0].levels[0].volume - 0.6).abs() < 1e-6);
        assert_eq!(mixer.layers.len(), 1);
        assert_eq!(mixer.layers[0].levels[0].mute, 0.25);
        assert_eq!(mixer.layers[0].triggers.len(), 1);
        assert_eq!(mixer.layers[0].triggers[0].release, 3.0);
    }
}
