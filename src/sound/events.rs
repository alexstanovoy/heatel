//! Sound event files (`vsndevts_c`): each event a game names (`Hero_Nevermore.Attack`) with the
//! sound files it picks among and how it plays them.

use std::sync::Arc;

use crate::budget::Budget;
use crate::coords::finite;
use crate::error::{Result, malformed};
use crate::kv3::Value;
use crate::resource::Resource;

/// Most events one file holds (the largest of the install has a few thousand).
pub(super) const MAX_EVENTS: usize = 1 << 16;
/// Most sound files one event picks among.
const MAX_FILES: usize = 1 << 12;
/// How many layers an event has besides itself (`soundevent_layer2`, `soundevent_layer3`).
const LAYERS: [(&str, &str); 2] = [
    ("soundevent_layer2", "soundevent_layer2_on"),
    ("soundevent_layer3", "soundevent_layer3_on"),
];

/// A sound event: what the game plays when it names the event.
#[derive(Debug, Clone, PartialEq)]
pub struct SoundEvent {
    /// The event's name (`Hero_Nevermore.Attack`).
    pub name: String,
    /// Its type, which gives the defaults of what it leaves out (`dota_src1_3d`,
    /// `dota_update_default`, `dota_null_start` for a silent one).
    pub kind: String,
    /// The sound files (`sounds/weapons/hero/nevermore/attack01.vsnd`) one play picks among;
    /// none for a silent event.
    pub files: Vec<String>,
    /// Scalar volume, 1 being the file's.
    pub volume: Option<f32>,
    /// Authored endpoints when the event specifies a volume range.
    pub volume_range: Option<(f32, f32)>,
    /// Pitch, 1 being the file's.
    pub pitch: Option<f32>,
    /// How far a play's pitch varies from `pitch`: the lowest and highest offset.
    pub pitch_jitter: Option<(f32, f32)>,
    /// The sound level in decibels at one metre, which sets how far it carries.
    pub sound_level: Option<f32>,
    /// The distance beyond which it is not heard.
    pub distance_max: Option<f32>,
    /// The mix group its volume is balanced in (`Weapons`, `Ultimates`).
    pub mix_group: Option<String>,
    /// How wide a stereo sound spreads around its origin.
    pub spread_radius: Option<f32>,
    /// Seconds before it starts.
    pub delay: Option<f32>,
    /// Seconds it fades in over.
    pub fade_in: Option<f32>,
    /// Seconds it fades out over.
    pub fade_out: Option<f32>,
    /// The length of the longest of its files, in seconds.
    pub duration: Option<f32>,
    /// The factor the volume gets on the entity of the player the game is played on.
    pub volume_on_player_mult: Option<f32>,
    /// Whether the volume follows the fog of war: heard only where the source is in sight.
    pub use_fog_of_war: Option<bool>,
    /// The radius about the source within which sight counts, when it follows the fog of war.
    pub fog_of_war_radius: Option<f32>,
    /// The events it plays along with.
    pub layers: Vec<SoundLayer>,
    /// How many of it may sound at once, and the instances that are repeats of one sound;
    /// what the event leaves unsaid its type gives ([`SoundStack`]).
    pub limits: SoundLimits,
}

/// What bounds the instances of a sound event: Dota's `soundevent_limiter` (at most
/// `limiter_max` at once, the oldest stopped for a new one unless `limiter_stop_oldest` is
/// off) and `soundevent_block` (a repeat within `block_duration` seconds and `block_distance`
/// units of a sounding instance is not played), the event's `stop_at_time` and the numbers a
/// limiter matches on. Every field is the file's own, unread: a field it does not state is none.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SoundLimits {
    /// Whether the limiter counts instances at all.
    pub limiter_on: Option<bool>,
    /// Most instances at once; 0 limits nothing.
    pub limiter_max: Option<f32>,
    /// Whether a limit counts the instances of one entity apart.
    pub limiter_match_entity: Option<bool>,
    /// Whether the oldest instance is the one stopped (else the new one is not played).
    pub limiter_stop_oldest: Option<bool>,
    /// The event name a limiter counts, if it names another's.
    pub limiter_event_name: Option<Arc<str>>,
    /// Whether repeats are blocked at all.
    pub block_multiple_instances: Option<bool>,
    /// Seconds a sounding instance blocks its repeats for.
    pub block_duration: Option<f32>,
    /// Units about a sounding instance within which a repeat is blocked.
    pub block_distance: Option<f32>,
    /// Seconds after which an instance is stopped; negative for never.
    pub stop_at_time: Option<f32>,
}

/// A sound event type (`dota_src1_3d`): what the events of the type leave unsaid, from
/// `soundstacks/*.vsndstck_c`.
#[derive(Debug, Clone, PartialEq)]
pub struct SoundStack {
    /// The type's name (`dota_src1_3d`).
    pub name: String,
    /// The limits its events get where they state none.
    pub limits: SoundLimits,
    /// The rest of what its events get where they state none.
    pub defaults: SoundDefaults,
}

/// What a sound event type gives the events that state none of these themselves.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SoundDefaults {
    /// The sound level in decibels.
    pub sound_level: Option<f32>,
    /// The distance beyond which it is not heard; negative for none.
    pub distance_max: Option<f32>,
    /// The factor on the entity of the player.
    pub volume_on_player_mult: Option<f32>,
    /// Whether the volume follows the fog of war.
    pub use_fog_of_war: Option<bool>,
    /// The radius about the source within which sight counts.
    pub fog_of_war_radius: Option<f32>,
}

/// An event played along with another.
#[derive(Debug, Clone, PartialEq)]
pub struct SoundLayer {
    /// The event's name.
    pub event: String,
    /// Whether the layer is switched on.
    pub on: bool,
}

/// The events of a `vsndevts_c` resource, in file order; a member that is not an event is left
/// out. Its KV3 or NTRO definitions are decoded within `budget`, and the events' own texts and lists are
/// charged to it before they are copied.
pub fn read_sound_events(resource: &Resource, budget: &mut Budget) -> Result<Vec<SoundEvent>> {
    events_of(&super::legacy::event_data(resource, budget)?, budget)
}

fn events_of(data: &Value, budget: &mut Budget) -> Result<Vec<SoundEvent>> {
    if matches!(data.unflagged(), Value::Null) {
        return Ok(Vec::new());
    }
    let root = data
        .as_object()
        .ok_or_else(|| malformed("vsndevts", "not an object"))?;
    if root.len() > MAX_EVENTS {
        return Err(malformed("vsndevts", "more events than any file has"));
    }
    budget.slots::<SoundEvent>(root.len())?;
    let mut out = Vec::with_capacity(root.len());
    for (name, value) in root.iter() {
        if value.as_object().is_some() {
            out.push(event(name, value, budget)?);
        }
    }
    Ok(out)
}

/// The texts an event keeps, each charged before it is copied.
fn texts(v: &Value, budget: &mut Budget) -> Result<EventTexts> {
    let mut text = |key: &str| v.str_field(key).map(|t| budget.copy(t)).transpose();
    Ok(EventTexts {
        kind: text("type")?,
        mix_group: text("mixgroup")?,
        layers: [text(LAYERS[0].0)?, text(LAYERS[1].0)?],
        limiter_event_name: limiter_event_name(|key| v.get(key))
            .map(|name| shared(name, budget))
            .transpose()?,
    })
}

struct EventTexts {
    kind: Option<String>,
    mix_group: Option<String>,
    layers: [Option<String>; 2],
    limiter_event_name: Option<Arc<str>>,
}

/// A text kept once and shared by whatever names it (an event resolved by its stack shares the
/// stack's), charged before it is copied.
fn shared(text: &str, budget: &mut Budget) -> Result<Arc<str>> {
    budget.charge(text.len() + 2 * size_of::<usize>())?;
    Ok(Arc::from(text))
}

#[derive(Default)]
pub(super) struct EventVolume {
    pub(super) scalar: Option<f32>,
    pub(super) range: Option<(f32, f32)>,
}

pub(super) fn parse_volume(value: &Value) -> Option<EventVolume> {
    let decimal = |text: &str| text.trim().parse::<f32>().ok().filter(|n| n.is_finite());
    let mut volume = EventVolume::default();
    match value.unflagged() {
        Value::String(text) => match text.split_once(',') {
            Some((first, last)) => volume.range = Some((decimal(first)?, decimal(last)?)),
            None => volume.scalar = Some(decimal(text)?),
        },
        Value::Array(values) | Value::TypedArray { items: values, .. } => {
            let [first, last] = values.as_slice() else {
                return None;
            };
            volume.range = Some((first.finite_f32()?, last.finite_f32()?));
        }
        value => volume.scalar = Some(value.finite_f32()?),
    }
    Some(volume)
}

fn event(name: &str, v: &Value, budget: &mut Budget) -> Result<SoundEvent> {
    let kept_name = budget.copy(name)?;
    let files = files(v.get("vsnd_files"), budget)?;
    let EventTexts {
        kind,
        mix_group,
        layers: [layer2, layer3],
        limiter_event_name,
    } = texts(v, budget)?;
    // A number that does not fit an f32 would read as 0 (or as nothing) and sound wrong without a
    // word, so it is refused, naming the event and the field.
    let mut refused = None;
    let mut number = |key: &str| {
        let field = v.get(key)?;
        let n = field
            .as_f64()
            .or_else(|| field.as_str()?.trim().parse().ok())?;
        let narrowed = n as f32;
        if !narrowed.is_finite() {
            refused.get_or_insert_with(|| {
                malformed(
                    "vsndevts",
                    format!("event {name}: {key} does not fit a number"),
                )
            });
            return None;
        }
        Some(narrowed)
    };
    let jitter = number("pitch_rand_min").zip(number("pitch_rand_max"));
    let volume = match v.get("volume") {
        Some(value) => parse_volume(value).ok_or_else(|| {
            malformed(
                "vsndevts",
                format!("event {name}: invalid volume or volume range"),
            )
        })?,
        None => EventVolume::default(),
    };
    let mut limits = limits(|key| v.get(key));
    limits.limiter_event_name = limiter_event_name;
    let event = SoundEvent {
        name: kept_name,
        kind: kind.unwrap_or_default(),
        files,
        volume: volume.scalar,
        volume_range: volume.range,
        pitch: number("pitch"),
        pitch_jitter: jitter,
        sound_level: number("soundlevel"),
        distance_max: number("distance_max"),
        mix_group,
        spread_radius: number("spread_radius"),
        delay: number("delay"),
        fade_in: number("volume_fade_in"),
        fade_out: number("volume_fade_out"),
        duration: number("vsnd_duration"),
        volume_on_player_mult: number("volume_on_player_mult"),
        use_fog_of_war: number("volume_use_FOW").map(|n| n != 0.0),
        fog_of_war_radius: number("volume_FOW_radius"),
        limits,
        layers: [layer2, layer3]
            .into_iter()
            .zip(LAYERS)
            .filter_map(|(event, (_, on))| {
                Some(SoundLayer {
                    event: event.filter(|e| !e.is_empty())?,
                    on: number(on).is_none_or(|n| n != 0.0),
                })
            })
            .collect(),
    };
    match refused {
        Some(err) => Err(err),
        None => Ok(event),
    }
}

/// The files of `vsnd_files`: one string, or a list of them, charged before they are copied.
fn files(value: Option<&Value>, budget: &mut Budget) -> Result<Vec<String>> {
    if let Some(one) = value.and_then(Value::as_str) {
        budget.slots::<String>(1)?;
        return Ok(vec![budget.copy(one)?]);
    }
    let list = value.and_then(Value::as_array).unwrap_or_default();
    if list.len() > MAX_FILES {
        return Err(malformed("vsndevts", "more files than any event has"));
    }
    budget.slots::<String>(list.len())?;
    list.iter()
        .filter_map(Value::as_str)
        .map(|file| budget.copy(file))
        .collect()
}

/// The limiter's event name a getter finds, when it names one.
pub(super) fn limiter_event_name<'a>(get: impl Fn(&str) -> Option<&'a Value>) -> Option<&'a str> {
    get("limiter_event_name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty() && *name != "0")
}

/// The limits a getter finds under their keys, but the limiter's event name, which the caller
/// copies; a stack states its numbers as strings.
fn limits<'a>(get: impl Fn(&str) -> Option<&'a Value>) -> SoundLimits {
    let number = |key: &str| {
        get(key).and_then(|v| match v.unflagged() {
            Value::String(text) => text.trim().parse::<f64>().ok(),
            other => other.as_f64(),
        })
    };
    let float = |key: &str| number(key).map(|n| finite(n as f32));
    let flag = |key: &str| number(key).map(|n| n != 0.0);
    SoundLimits {
        limiter_on: flag("limiter_on"),
        limiter_max: float("limiter_max"),
        limiter_match_entity: flag("limiter_match_entity"),
        limiter_stop_oldest: get("limiter_stop_oldest").and_then(|v| match v.unflagged() {
            Value::String(text) => Some(text != "false" && text != "0"),
            other => other.as_f64().map(|n| n != 0.0),
        }),
        limiter_event_name: None,
        block_multiple_instances: flag("block_multiple_instances"),
        block_duration: float("block_duration"),
        block_distance: float("block_distance"),
        stop_at_time: float("stop_at_time"),
    }
}

/// The event types of a `vsndstck_c` resource, in file order, with the defaults their public
/// variables (`operator_variables` of the operator named `public`) give; a member without
/// them is left out. Its KV3 or legacy text definitions are decoded within `budget`, and the types' own texts are
/// charged to it before they are copied.
pub fn read_sound_stacks(resource: &Resource, budget: &mut Budget) -> Result<Vec<SoundStack>> {
    let data = super::legacy::stack_data(resource, budget)?;
    let root = data
        .as_object()
        .ok_or_else(|| malformed("vsndstck", "not an object"))?;
    if root.len() > MAX_EVENTS {
        return Err(malformed("vsndstck", "more types than any file has"));
    }
    budget.slots::<SoundStack>(root.len())?;
    let mut out = Vec::with_capacity(root.len());
    for (name, stack) in root.iter() {
        let Some(variables) = public_operator_variables(stack) else {
            continue;
        };
        // Each variable is `{data_type, value}`.
        let value = |key: &str| variables.get(key).and_then(|v| v.get("value"));
        let mut limits = limits(value);
        limits.limiter_event_name = limiter_event_name(value)
            .map(|name| shared(name, budget))
            .transpose()?;
        let defaults = stack_defaults(name, |key| variables.get(key).and_then(|v| v.get("value")))?;
        out.push(SoundStack {
            name: budget.copy(name)?,
            limits,
            defaults,
        });
    }
    Ok(out)
}

pub(super) fn public_operator_variables(stack: &Value) -> Option<&Value> {
    let public = stack
        .array("operators")
        .iter()
        .find(|op| op.str_field("name") == Some("public"))
        .or_else(|| stack.get("public"))?;
    public.get("operator_variables")
}

/// The defaults a stack states under their keys; a stack states its numbers as strings. A number
/// that does not fit an f32 refuses the stack, naming it and the field.
fn stack_defaults<'a>(
    stack: &str,
    get: impl Fn(&str) -> Option<&'a Value>,
) -> Result<SoundDefaults> {
    let float = |key: &str| -> Result<Option<f32>> {
        let Some(n) = get(key).and_then(|v| match v.unflagged() {
            Value::String(text) => text.trim().parse::<f64>().ok(),
            other => other.as_f64(),
        }) else {
            return Ok(None);
        };
        let narrowed = n as f32;
        if narrowed.is_finite() {
            Ok(Some(narrowed))
        } else {
            Err(malformed(
                "vsndstck",
                format!("type {stack}: {key} does not fit a number"),
            ))
        }
    };
    Ok(SoundDefaults {
        sound_level: float("soundlevel")?,
        distance_max: float("distance_max")?,
        volume_on_player_mult: float("volume_on_player_mult")?,
        use_fog_of_war: float("volume_use_FOW")?.map(|n| n != 0.0),
        fog_of_war_radius: float("volume_FOW_radius")?,
    })
}

impl SoundLimits {
    /// These limits with the gaps filled from `defaults`.
    #[must_use]
    pub fn or(&self, defaults: &SoundLimits) -> SoundLimits {
        SoundLimits {
            limiter_on: self.limiter_on.or(defaults.limiter_on),
            limiter_max: self.limiter_max.or(defaults.limiter_max),
            limiter_match_entity: self.limiter_match_entity.or(defaults.limiter_match_entity),
            limiter_stop_oldest: self.limiter_stop_oldest.or(defaults.limiter_stop_oldest),
            limiter_event_name: self
                .limiter_event_name
                .clone()
                .or_else(|| defaults.limiter_event_name.clone()),
            block_multiple_instances: self
                .block_multiple_instances
                .or(defaults.block_multiple_instances),
            block_duration: self.block_duration.or(defaults.block_duration),
            block_distance: self.block_distance.or(defaults.block_distance),
            stop_at_time: self.stop_at_time.or(defaults.stop_at_time),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kv3::Object;

    fn obj(entries: &[(&str, Value)]) -> Object {
        let mut o = Object::with_capacity(entries.len());
        for (k, v) in entries {
            o.push((*k).to_owned(), v.clone());
        }
        o
    }

    fn event_of(name: &str, entries: &[(&str, Value)]) -> Result<SoundEvent> {
        event(name, &Value::Object(obj(entries)), &mut Budget::default())
    }

    #[test]
    fn a_numeric_volume_is_read() {
        let event = event_of("Test.Event", &[("volume", Value::Float(0.6))]).expect("an event");
        assert_eq!(event.volume, Some(0.6));
    }

    #[test]
    fn a_volume_range_preserves_both_endpoints() {
        let event = event_of("Test.Event", &[("volume", Value::from("0.8,1.0"))])
            .expect("authored volume range");
        assert_eq!(event.volume, None);
        assert_eq!(event.volume_range, Some((0.8, 1.0)));

        let err = event_of("Test.Event", &[("volume", Value::from("0.8,invalid"))])
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("Test.Event") && err.contains("invalid volume or volume range"),
            "{err}"
        );
    }

    #[test]
    fn a_stack_states_its_defaults_as_strings_and_an_event_its_player_and_fog_fields_as_numbers() {
        let stack = obj(&[
            ("soundlevel", Value::String("70".into())),
            ("volume_on_player_mult", Value::String("1.250000".into())),
            ("volume_use_FOW", Value::String("0.000000".into())),
        ]);
        let defaults = stack_defaults("t", |key| stack.get(key)).expect("defaults");
        assert_eq!(defaults.sound_level, Some(70.0));
        assert_eq!(defaults.volume_on_player_mult, Some(1.25));
        assert_eq!(defaults.use_fog_of_war, Some(false));
        assert_eq!(defaults.distance_max, None);

        let event = event_of(
            "Test.Event",
            &[
                ("volume_use_FOW", Value::Float(1.0)),
                ("volume_FOW_radius", Value::Float(300.0)),
            ],
        )
        .expect("an event");
        assert_eq!(event.use_fog_of_war, Some(true));
        assert_eq!(event.fog_of_war_radius, Some(300.0));
    }

    #[test]
    fn a_distance_max_too_large_for_a_number_refuses_the_event_naming_it() {
        let err = event_of("Far.Event", &[("distance_max", Value::Float(1e300))])
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("Far.Event") && err.contains("distance_max does not fit"),
            "{err}"
        );
    }

    #[test]
    fn a_default_too_large_for_a_number_refuses_the_stack_naming_it() {
        let stack = obj(&[("distance_max", Value::String("1e300".into()))]);
        let err = stack_defaults("dota_x", |key| stack.get(key))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("dota_x") && err.contains("distance_max does not fit"),
            "{err}"
        );
    }

    #[test]
    fn null_root_vsndevts_reads_as_empty_dictionary() {
        let events = events_of(&Value::Null, &mut Budget::default()).unwrap();
        assert!(events.is_empty());
        let mut graph = crate::sound::SoundEventGraph::default();
        graph
            .add_events(Value::Null, &mut Budget::default())
            .unwrap();
    }
}
