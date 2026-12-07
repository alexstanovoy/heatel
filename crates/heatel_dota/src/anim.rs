//! Dota 2 animation event helpers over [`heatel::anim::AnimEvent`].

use heatel::anim::{AnimEvent, EventData};

/// Extracts the sound event name from an `AE_DOTA_PLAY_SOUND_ATTACK` animation event.
///
/// Returns `Some("")` when the event uses the unit's own default attack sound set,
/// `Some(name)` when an explicit override sound event is named, or `None` for any other event.
pub fn attack_sound(event: &AnimEvent) -> Option<&str> {
    if event.name != "AE_DOTA_PLAY_SOUND_ATTACK" {
        return None;
    }
    match &event.data {
        EventData::AttackSound { sound } => Some(sound.as_str()),
        EventData::Other(data) => Some(
            data.as_ref()
                .and_then(|value| value.get("name"))
                .and_then(heatel::kv3::Value::as_str)
                .unwrap_or(""),
        ),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use heatel::kv3::Value;

    use super::*;

    #[test]
    fn extracts_attack_sound_override_or_empty_default() {
        let default_event = AnimEvent {
            name: "AE_DOTA_PLAY_SOUND_ATTACK".to_owned(),
            frame: 12,
            end_frame: None,
            cycle: 0.4,
            data: EventData::Other(Some(Value::object([("name", Value::from(""))]))),
        };
        assert_eq!(attack_sound(&default_event), Some(""));

        let named_event = AnimEvent {
            name: "AE_DOTA_PLAY_SOUND_ATTACK".to_owned(),
            frame: 12,
            end_frame: None,
            cycle: 0.4,
            data: EventData::Other(Some(Value::object([(
                "name",
                Value::from("Hero_Pudge.Attack"),
            )]))),
        };
        assert_eq!(attack_sound(&named_event), Some("Hero_Pudge.Attack"));

        let missing_data = AnimEvent {
            name: "AE_DOTA_PLAY_SOUND_ATTACK".to_owned(),
            frame: 12,
            end_frame: None,
            cycle: 0.4,
            data: EventData::Other(None),
        };
        assert_eq!(attack_sound(&missing_data), Some(""));

        let other_event = AnimEvent {
            name: "AE_CL_PLAYSOUND".to_owned(),
            frame: 1,
            end_frame: None,
            cycle: 0.1,
            data: EventData::Other(None),
        };
        assert_eq!(attack_sound(&other_event), None);
    }
}
