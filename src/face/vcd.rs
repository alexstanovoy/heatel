//! Facial choreography scenes (`.vcd_c`, KV3 `vcd3` in their `DATA`), such as Dota's heroes'
//! idle expressions (`IdleExpression` of `scripts/npc/heroes/npc_dota_hero_<name>.txt`). Read
//! here are what moves a face: the scene's loop and its `flexanimation` events, each with its
//! stretch of the scene, its ramp (the weight it is laid over the face with, a Hermite curve
//! with explicit slopes) and its flex controller tracks (values normalized to each track's
//! range, at seconds into the event).

use crate::error::{Result, malformed};
use crate::kv3::Value;

const WHAT: &str = "vcd";
/// Most events, tracks of an event, keys of a curve; a hero's idle scene has 3 events of up to
/// 16 tracks with up to a few hundred samples each.
const MAX_EVENTS: usize = 256;
const MAX_TRACKS: usize = 256;
const MAX_KEYS: usize = 1 << 14;
/// Largest time or value read; a scene lasts seconds.
const MAX_NUMBER: f32 = 360_000.0;

/// The flex animation of a choreography scene.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    /// The scene's loop, when it loops forever: on reaching the second time it goes back to the
    /// first.
    pub looping: Option<(f32, f32)>,
    /// Its flex animation events, of every actor and channel, in file order.
    pub events: Vec<FlexEvent>,
}

/// A `flexanimation` event.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FlexEvent {
    /// Seconds into the scene it starts and ends at.
    pub start: f32,
    /// See [`start`](Self::start).
    pub end: f32,
    /// Its weight over its stretch (seconds into it); empty for a weight of 1 throughout.
    pub ramp: Vec<RampKey>,
    /// Its controller tracks; disabled tracks are left out.
    pub tracks: Vec<FlexTrack>,
}

/// A key of an event's ramp: a cubic Hermite curve through the keys, with each key's slopes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RampKey {
    /// Seconds into the event.
    pub x: f32,
    /// The weight there.
    pub y: f32,
    /// The slope arriving at the key and the one leaving it.
    pub slope_in: f32,
    /// See [`slope_in`](Self::slope_in).
    pub slope_out: f32,
}

/// A flex controller's track of an event.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FlexTrack {
    /// The controller's name.
    pub name: String,
    /// The controller's range the values are normalized to (0 is `min`, 1 is `max`).
    pub min: f32,
    /// See [`min`](Self::min).
    pub max: f32,
    /// Seconds into the event and the normalized value there, in time order.
    pub samples: Vec<(f32, f32)>,
}

fn float(v: &Value, key: &str) -> Option<f32> {
    v.f32_field(key).filter(|f| f.abs() <= MAX_NUMBER)
}

fn bounded<'a>(list: &'a [Value], max: usize, what: &str) -> Result<&'a [Value]> {
    if list.len() > max {
        return Err(malformed(WHAT, format!("more than {max} {what}")));
    }
    Ok(list)
}

impl Scene {
    /// Reads the facial tracks of a compiled choreography resource.
    pub fn parse(bytes: &[u8], budget: &mut crate::Budget) -> Result<Self> {
        let resource = crate::Resource::parse_in(bytes, budget)?;
        let before = budget.spent();
        let data = resource
            .data_in(budget)
            .ok_or_else(|| malformed(WHAT, "no DATA block"))??;
        // The scene keeps copies of the controller names and keys in the decoded tree.
        budget.charge(budget.spent() - before)?;
        Self::read(&data)
    }

    /// The flex animation of a scene's `DATA` (decoded KV3).
    ///
    /// # Errors
    ///
    /// An event without its times, timed in fractions of itself (an old scene), a ramp key, track
    /// or sample without its numbers, samples out of time order, and more than 256 events or
    /// tracks of an event, or 16384 keys of a curve.
    pub fn read(data: &Value) -> Result<Self> {
        let mut scene = Self::default();
        for event in bounded(data.array("events"), MAX_EVENTS, "scene events")? {
            let looping = event.str_field("type") == Some("loop")
                && event.get("loopcount").and_then(Value::as_i64) == Some(-1);
            if let (true, Some(from), Some(to)) = (
                looping,
                float(event, "start_time"),
                float(event, "end_time"),
            ) && from < to
            {
                scene.looping = Some((from, to));
                break;
            }
        }
        for actor in bounded(data.array("actors"), MAX_EVENTS, "actors")? {
            if actor.get("active").and_then(Value::as_bool) == Some(false) {
                continue;
            }
            for channel in bounded(actor.array("channels"), MAX_EVENTS, "channels")? {
                if channel.get("active").and_then(Value::as_bool) == Some(false) {
                    continue;
                }
                for event in channel.array("events") {
                    if event.str_field("type") != Some("flexanimation")
                        || event.get("active").and_then(Value::as_bool) == Some(false)
                    {
                        continue;
                    }
                    if scene.events.len() >= MAX_EVENTS {
                        return Err(malformed(WHAT, "too many events"));
                    }
                    scene.events.push(flex_event(event)?);
                }
            }
        }
        Ok(scene)
    }

    /// Visits each active track in scene order with its controller value and event weight.
    pub fn sample_flex(&self, mut time: f32, mut apply: impl FnMut(&str, f32, f32)) {
        if let Some((start, end)) = self.looping
            && time >= end
            && end > start
        {
            time = start + (time - end).rem_euclid(end - start);
        }
        for event in &self.events {
            if !(event.start..=event.end).contains(&time) {
                continue;
            }
            let position = time - event.start;
            let blend = ramp_weight(&event.ramp, position);
            for track in &event.tracks {
                if let Some(value) = track_value(&track.samples, position) {
                    apply(
                        &track.name,
                        track.min + value.clamp(0.0, 1.0) * (track.max - track.min),
                        blend,
                    );
                }
            }
        }
    }
}

fn ramp_weight(keys: &[RampKey], time: f32) -> f32 {
    let upper = keys.partition_point(|key| key.x <= time);
    let previous = upper.checked_sub(1).and_then(|index| keys.get(index));
    let weight = match (previous, keys.get(upper)) {
        (Some(a), Some(b)) => {
            let span = b.x - a.x;
            hermite(
                a.y,
                b.y,
                a.slope_out * span,
                b.slope_in * span,
                (time - a.x) / span,
            )
        }
        (Some(a), None) | (None, Some(a)) => a.y,
        (None, None) => 1.0,
    };
    weight.clamp(0.0, 1.0)
}

fn track_value(keys: &[(f32, f32)], time: f32) -> Option<f32> {
    let upper = keys.partition_point(|&(at, _)| at <= time);
    let previous = upper.checked_sub(1).and_then(|index| keys.get(index));
    match (previous, keys.get(upper)) {
        (Some(&(start, a)), Some(&(end, b))) => {
            let span = end - start;
            let (earlier, before) = keys[upper.saturating_sub(2)];
            let (later, after) = keys[(upper + 1).min(keys.len() - 1)];
            let tangent = |elapsed, delta| {
                if elapsed > 0.0 {
                    delta * span / elapsed
                } else {
                    0.0
                }
            };
            let change = b - a;
            let outgoing = (tangent(start - earlier, a - before) + change) * 0.5;
            let incoming = (tangent(later - end, after - b) + change) * 0.5;
            Some(hermite(a, b, outgoing, incoming, (time - start) / span))
        }
        (Some(&(_, value)), None) | (None, Some(&(_, value))) => Some(value),
        (None, None) => None,
    }
}

fn hermite(a: f32, b: f32, outgoing: f32, incoming: f32, time: f32) -> f32 {
    let squared = time * time;
    let cubed = squared * time;
    a + (b - a) * (3.0 * squared - 2.0 * cubed)
        + outgoing * (cubed - 2.0 * squared + time)
        + incoming * (cubed - squared)
}

fn flex_event(event: &Value) -> Result<FlexEvent> {
    let (Some(start), Some(end)) = (float(event, "start_time"), float(event, "end_time")) else {
        return Err(malformed(WHAT, "an event without its times"));
    };
    if event.get("samples_use_time").and_then(Value::as_bool) == Some(false) {
        return Err(malformed(WHAT, "an event timed in fractions"));
    }
    let keys = event
        .get("event_ramp_curve")
        .map_or(&[][..], |r| r.array("m_spline"));
    let ramp: Vec<_> = bounded(keys, MAX_KEYS, "ramp keys")?
        .iter()
        .map(|key| {
            let n = ["x", "y", "m_flSlopeIncoming", "m_flSlopeOutgoing"].map(|k| float(key, k));
            let [Some(x), Some(y), Some(slope_in), Some(slope_out)] = n else {
                return Err(malformed(WHAT, "a ramp key"));
            };
            Ok(RampKey {
                x,
                y,
                slope_in,
                slope_out,
            })
        })
        .collect::<Result<_>>()?;
    if ramp
        .windows(2)
        .any(|keys: &[RampKey]| keys[0].x > keys[1].x)
    {
        return Err(malformed(WHAT, "ramp keys out of order"));
    }
    let mut tracks = Vec::new();
    for track in bounded(event.array("flexanimations"), MAX_TRACKS, "tracks")? {
        if track.get("disabled").and_then(Value::as_bool) != Some(true) {
            tracks.push(flex_track(track)?);
        }
    }
    Ok(FlexEvent {
        start,
        end,
        ramp,
        tracks,
    })
}

fn flex_track(track: &Value) -> Result<FlexTrack> {
    let name = track
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let (min, max) = (
        float(track, "min").unwrap_or(0.0),
        float(track, "max").unwrap_or(1.0),
    );
    if name.is_empty() || min > max {
        return Err(malformed(WHAT, "a track's controller or range"));
    }
    let mut samples = Vec::new();
    for sample in bounded(track.array("samples"), MAX_KEYS, "samples")? {
        let (Some(t), Some(v)) = (float(sample, "time"), float(sample, "value")) else {
            return Err(malformed(WHAT, "a sample"));
        };
        if samples.last().is_some_and(|&(last, _)| t < last) {
            return Err(malformed(WHAT, "samples out of order"));
        }
        samples.push((t, v));
    }
    Ok(FlexTrack {
        name: name.to_owned(),
        min,
        max,
        samples,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_a_looped_flex_track_in_controller_units_with_its_event_ramp() {
        let scene = Scene {
            looping: Some((0.5, 2.0)),
            events: vec![FlexEvent {
                start: 0.0,
                end: 1.0,
                ramp: vec![
                    RampKey {
                        x: 0.0,
                        y: 0.0,
                        slope_in: 1.0,
                        slope_out: 1.0,
                    },
                    RampKey {
                        x: 1.0,
                        y: 1.0,
                        slope_in: 1.0,
                        slope_out: 1.0,
                    },
                ],
                tracks: vec![FlexTrack {
                    name: "jaw".to_owned(),
                    min: -1.0,
                    max: 1.0,
                    samples: vec![(0.0, 0.5), (1.0, 1.0)],
                }],
            }],
        };
        let mut sampled = Vec::new();
        scene.sample_flex(2.0, |name, value, ramp| {
            sampled.push((name.to_owned(), value, ramp))
        });
        assert_eq!(sampled, [("jaw".to_owned(), 0.5, 0.5)]);
    }
}
