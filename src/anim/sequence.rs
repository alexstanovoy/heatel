//! What a model's sequences say about themselves: the activities they play for (with the
//! modifiers Dota picks them by), their length, and the events animators put in them (a sound at
//! a footstep, a particle at the moment of a swing). The `ASEQ` block names the sequences and
//! their activities, the `ANIM` block holds the animations they play, with the events.

use super::clip::{block, listing};
use crate::budget::Budget;
use crate::coords::finite;
use crate::error::{Result, malformed};
use crate::kv3::{Flag, FlaggedValue, Value};
use crate::resource::Resource;

/// Most sequences a model has (the largest hero here has about 700).
pub(super) const MAX_SEQUENCES: usize = 1 << 14;
/// Most events all the sequences of a model carry together.
const MAX_EVENTS: usize = 1 << 16;
/// Most activity entries (activities and their modifiers) one sequence names.
const MAX_ACTIVITY_ENTRIES: usize = 64;
/// Frame rates outside this are not an animation's.
const MIN_FPS: f32 = 1e-3;
const MAX_FPS: f32 = 10_000.0;
/// What an activity's name starts with; the entries after it, up to the next, are its modifiers.
const ACTIVITY_PREFIX: &str = "ACT_";

/// A sequence of a model: one thing it can play.
#[derive(Debug, Clone, PartialEq)]
pub struct Sequence {
    /// The sequence's name (`attack01_fast`, `run_anim`).
    pub name: String,
    /// The activities it plays for. Dota picks the sequence of an activity whose modifiers it
    /// has, by weight; a sequence without any is only played by name.
    pub activities: Vec<Activity>,
    /// Whether it loops.
    pub looping: bool,
    /// The frames of its animation (the first one it plays, for a blend). Zero when a
    /// standalone sequence defines no animation data.
    pub frames: u32,
    /// Its frame rate, in frames a second. One when a standalone sequence has no frame data.
    pub fps: f32,
    /// The events of its animation, by frame.
    pub events: Vec<AnimEvent>,
}

impl Sequence {
    /// The time of its last frame in seconds, as [`Clip::duration`](super::Clip::duration) counts
    /// it: `(frames - 1) / fps`.
    pub fn duration(&self) -> f32 {
        self.frames.saturating_sub(1) as f32 / self.fps
    }

    /// The seconds at which `frame` plays.
    pub fn time_of(&self, frame: u32) -> f32 {
        frame as f32 / self.fps
    }
}

/// An activity a sequence plays for, and the modifiers it needs.
#[derive(Debug, Clone, PartialEq)]
pub struct Activity {
    /// Dota's name (`ACT_DOTA_ATTACK`).
    pub name: String,
    /// How likely it is picked among the sequences that fit (higher is likelier).
    pub weight: u32,
    /// The modifiers (`fast`, `injured`, `haste`) the unit must have for it to be picked.
    pub modifiers: Vec<String>,
}

/// An event in an animation.
#[derive(Debug, Clone, PartialEq)]
pub struct AnimEvent {
    /// Source's name of the event (`AE_CL_PLAYSOUND`).
    pub name: String,
    /// The frame it fires on.
    pub frame: u32,
    /// The frame a span event ends on; none for a moment.
    pub end_frame: Option<u32>,
    /// Where in the animation it fires, `0..=1`.
    pub cycle: f32,
    /// What the event says, for the kinds this crate knows.
    pub data: EventData,
}

/// What an animation event says.
#[derive(Debug, Clone, PartialEq)]
pub enum EventData {
    /// `AE_CL_PLAYSOUND`: a sound event (`Hero_Pudge.Footsteps`).
    PlaySound {
        /// The sound event's name.
        sound: String,
        /// Whether changing the sequence stops it.
        stop_on_seq_change: bool,
        /// The tag a `SuppressTag` event can switch it off by.
        tag: Option<String>,
    },
    /// `AE_DOTA_PLAY_SOUND_ATTACK`: the attack sound of the unit's sound set; `sound` names one
    /// instead when it is not empty.
    AttackSound {
        /// The sound event's name, empty for the unit's own.
        sound: String,
    },
    /// `AE_CL_CREATE_PARTICLE_EFFECT_CFG`: a particle system, started the way its configuration
    /// says (`absorigin_follow`, `point_follow`: where it is attached and whether it follows).
    Particle {
        /// The particle system's resource name (`particles/.../nvm_atk_blur.vpcf`).
        particle: String,
        /// The configuration's name.
        config: String,
        /// Whether it stays after its unit is gone.
        detach_from_owner: bool,
        /// Whether it plays even where effects are reduced.
        always_run: bool,
        /// Whether changing the sequence ends it.
        stop_on_seq_change: bool,
        /// Whether changing the sequence ends it without letting it fade.
        stop_immediately: bool,
        /// Whether several of its events share one system.
        aggregate: bool,
        /// The tag a `SuppressTag` event can switch it off by.
        tag: Option<String>,
    },
    /// `AE_CL_SPEECH`: a line of the voice, by response rule concept.
    Speech {
        /// The concept (`TLK_DOTA_CUSTOM`).
        concept: String,
        /// The criteria it is asked with (`special_spawn=pudge_loadout_spawn,...`).
        criteria: String,
    },
    /// `AE_CL_CREATE_ANIM_SCOPE_PROP`: a model that comes with the animation.
    Prop {
        /// The model's resource name.
        model: String,
        /// The attachment it is placed on; none for the unit's origin.
        attachment: Option<String>,
        /// The activity it plays.
        activity: String,
        /// Whether it is parented to the unit.
        parent: bool,
        /// Its skin.
        material_group: String,
    },
    /// `AE_CL_SUPPRESS_EVENTS_WITH_TAG`: switches the events with a tag off or on.
    SuppressTag {
        /// The tag.
        tag: String,
        /// Off (true) or on.
        suppress: bool,
    },
    /// Any other event (cloth, footstep dust, game-specific events, ...): carries the raw
    /// `m_EventData` value when present.
    Other(Option<Value>),
}

/// The sequences of the model `resource`, in the order the model lists them (its sequences,
/// then the animations no sequence names). For a standalone sequence library, each authored
/// descriptor is returned with its metadata and no frame data.
pub fn read_sequences(resource: &Resource) -> Result<Vec<Sequence>> {
    let mut budget = Budget::named("animation");
    let ctrl = resource.kv3_in(b"CTRL", &mut budget).transpose()?;
    let Some(embedded) = ctrl
        .as_ref()
        .and_then(|ctrl| ctrl.root.get("embedded_animation"))
    else {
        return match standalone_data(resource, &mut budget)? {
            Some(data) => read_standalone(&data, &mut budget),
            None => Ok(Vec::new()),
        };
    };
    let Some(anim) = block(resource, embedded, "anim_data_block", &mut budget)? else {
        return Ok(Vec::new());
    };
    let sequences = block(resource, embedded, "seqgroup_data_block", &mut budget)?;
    let descs = anim.array("m_animArray");
    let mut out = Vec::new();
    let mut events = 0;
    for (name, desc, sequence) in listing(sequences.as_ref(), descs, &mut budget)? {
        let (flags, activities) = match sequence {
            Some(seq) => (seq.get("m_flags"), seq.get("m_activityArray")),
            None => (desc.get("m_flags"), desc.get("m_activityArray")),
        };
        let own = read_events(desc, &mut events, &mut budget)?;
        budget.slots::<Sequence>(1)?;
        out.push(Sequence {
            name: budget.copy(name)?,
            activities: read_activities(activities, &mut budget)?,
            looping: flags.and_then(|f| f.get("m_bLooping")?.as_bool()) == Some(true),
            frames: frames(desc),
            fps: frame_rate(desc),
            events: own,
        });
    }
    Ok(out)
}

pub(super) fn standalone_data(resource: &Resource, budget: &mut Budget) -> Result<Option<Value>> {
    Ok(resource.data_in(budget).transpose()?.filter(|data| {
        data.get("m_localS1SeqDescArray")
            .is_some_and(|rows| rows.as_array().is_some())
    }))
}

fn read_standalone(data: &Value, budget: &mut Budget) -> Result<Vec<Sequence>> {
    let rows = data.array("m_localS1SeqDescArray");
    if rows.len() > MAX_SEQUENCES {
        return Err(malformed("animation", "too many sequence descriptors"));
    }
    budget.slots::<Sequence>(rows.len())?;
    rows.iter()
        .map(|row| {
            Ok(Sequence {
                name: budget.copy(row.str_field("m_sName").unwrap_or_default())?,
                activities: read_activities(row.get("m_activityArray"), budget)?,
                looping: row
                    .get("m_flags")
                    .and_then(|flags| flags.get("m_bLooping")?.as_bool())
                    == Some(true),
                frames: 0,
                fps: 1.0,
                events: Vec::new(),
            })
        })
        .collect()
}

pub(super) fn frames(desc: &Value) -> u32 {
    frame_data(desc)
        .1
        .and_then(Value::as_u64)
        .map_or(0, |f| u32::try_from(f).unwrap_or(u32::MAX))
}

/// Legacy standalone animations store the frame table directly on the descriptor.
pub(super) fn frame_data(desc: &Value) -> (&Value, Option<&Value>) {
    match desc
        .get("m_pData")
        .filter(|data| data.as_object().is_some())
    {
        Some(data) => (data, data.get("m_nFrames")),
        None => (desc, desc.get("numframes")),
    }
}

pub(super) fn frame_rate(desc: &Value) -> f32 {
    let fps = finite(desc.get("fps").and_then(Value::as_f64).unwrap_or(0.0) as f32);
    // A rate of zero or less plays at one frame a second, as the clips do.
    if fps <= 0.0 {
        1.0
    } else {
        fps.clamp(MIN_FPS, MAX_FPS)
    }
}

/// The activities of an `m_activityArray`: each `ACT_` entry, with the plain entries after it as
/// its modifiers. Plain entries before any activity belong to none and are left out.
fn read_activities(entries: Option<&Value>, budget: &mut Budget) -> Result<Vec<Activity>> {
    let entries = entries.map_or(&[][..], Value::slice);
    check_activity_count(entries)?;
    let mut out: Vec<Activity> = Vec::new();
    for entry in entries {
        let name = entry.str_field("m_name").unwrap_or_default();
        if name.starts_with(ACTIVITY_PREFIX) {
            let weight = entry.get("m_nWeight").and_then(Value::as_u64);
            budget.slots::<Activity>(1)?;
            out.push(Activity {
                name: budget.copy(name)?,
                weight: weight.map_or(1, |w| u32::try_from(w).unwrap_or(u32::MAX)),
                modifiers: Vec::new(),
            });
        } else if let (false, Some(last)) = (name.is_empty(), out.last_mut()) {
            budget.slots::<String>(1)?;
            last.modifiers.push(budget.copy(name)?);
        }
    }
    Ok(out)
}

pub(super) fn check_activity_count(entries: &[Value]) -> Result<()> {
    if entries.len() > MAX_ACTIVITY_ENTRIES {
        return Err(malformed(
            "animation",
            "more activities than any sequence has",
        ));
    }
    Ok(())
}

/// The events of an animation, charged to `total` and `budget`, sorted by frame (stably).
pub(super) fn read_events(
    desc: &Value,
    total: &mut usize,
    budget: &mut Budget,
) -> Result<Vec<AnimEvent>> {
    let list = desc.array("m_eventArray");
    *total += list.len();
    if *total > MAX_EVENTS {
        return Err(malformed("animation", "more events than any model has"));
    }
    budget.slots::<AnimEvent>(list.len())?;
    let mut out = Vec::with_capacity(list.len());
    for entry in list {
        out.push(event(entry, budget)?);
    }
    out.sort_by_key(|e| e.frame);
    Ok(out)
}

fn event(value: &Value, budget: &mut Budget) -> Result<AnimEvent> {
    let name = value.str_field("m_sEventName").unwrap_or_default();
    let frame = |key| value.usize_field(key).and_then(|f| u32::try_from(f).ok());
    let data = match value.get("m_EventData") {
        Some(d) => event_data(name, d, budget)?,
        None => EventData::Other(None),
    };
    Ok(AnimEvent {
        name: budget.copy(name)?,
        frame: frame("m_nFrame").unwrap_or(0),
        end_frame: frame("m_nEndFrame"),
        cycle: value.f32_field("m_flCycle").unwrap_or(0.0),
        data,
    })
}

fn event_data(name: &str, d: &Value, budget: &mut Budget) -> Result<EventData> {
    let flag = |key: &str| d.get(key).and_then(Value::as_bool) == Some(true);
    match name {
        "AE_CL_PLAYSOUND" => Ok(EventData::PlaySound {
            sound: budget.copy(d.str_field("name").unwrap_or_default())?,
            stop_on_seq_change: flag("stop_on_seq_change"),
            tag: opt_text(d, "tags", budget)?,
        }),
        "AE_DOTA_PLAY_SOUND_ATTACK" => Ok(EventData::AttackSound {
            sound: budget.copy(d.str_field("name").unwrap_or_default())?,
        }),
        "AE_CL_CREATE_PARTICLE_EFFECT_CFG" => Ok(EventData::Particle {
            particle: budget.copy(d.str_field("name").unwrap_or_default())?,
            config: budget.copy(d.str_field("config").unwrap_or_default())?,
            detach_from_owner: flag("detach_from_owner"),
            always_run: flag("always_run"),
            stop_on_seq_change: flag("stop_on_seq_change"),
            stop_immediately: flag("stop_immediately"),
            aggregate: flag("aggregate"),
            tag: opt_text(d, "tags", budget)?,
        }),
        "AE_CL_SPEECH" => Ok(EventData::Speech {
            concept: budget.copy(d.str_field("concept").unwrap_or_default())?,
            criteria: budget.copy(d.str_field("criteria").unwrap_or_default())?,
        }),
        "AE_CL_CREATE_ANIM_SCOPE_PROP" => Ok(EventData::Prop {
            model: budget.copy(d.str_field("name").unwrap_or_default())?,
            attachment: opt_text(d, "attachment", budget)?,
            activity: budget.copy(d.str_field("activity").unwrap_or_default())?,
            parent: flag("parent"),
            material_group: budget.copy(d.str_field("materialgroup").unwrap_or_default())?,
        }),
        "AE_CL_SUPPRESS_EVENTS_WITH_TAG" => Ok(EventData::SuppressTag {
            tag: budget.copy(d.str_field("tag").unwrap_or_default())?,
            suppress: flag("suppress"),
        }),
        _ => {
            charge_value(d, budget)?;
            Ok(EventData::Other(Some(d.clone())))
        }
    }
}

fn opt_text(d: &Value, key: &str, budget: &mut Budget) -> Result<Option<String>> {
    d.str_field(key)
        .filter(|t| !t.is_empty())
        .map(|t| budget.copy(t))
        .transpose()
}

fn charge_value(root: &Value, budget: &mut Budget) -> Result<()> {
    let mut stack = vec![root];
    while let Some(value) = stack.pop() {
        match value {
            Value::Null | Value::Bool(_) | Value::Int(_) | Value::UInt(_) | Value::Float(_) => {}
            Value::String(text) => {
                if !text.is_empty() {
                    budget.string_of(text.len())?;
                }
            }
            Value::Blob(bytes) => budget.bytes(bytes.len())?,
            Value::Array(items) | Value::TypedArray { items, .. } => {
                budget.slots::<Value>(items.len())?;
                stack.extend(items.iter());
            }
            Value::Flagged(flagged) => {
                budget.slots::<FlaggedValue>(1)?;
                if let Flag::Text(name) = &flagged.flag
                    && !name.is_empty()
                {
                    budget.string_of(name.len())?;
                }
                stack.push(&flagged.value);
            }
            Value::Object(object) => {
                budget.slots::<(String, Value)>(object.len())?;
                for (key, member) in object.iter() {
                    if !key.is_empty() {
                        budget.string_of(key.len())?;
                    }
                    stack.push(member);
                }
            }
        }
    }
    Ok(())
}
