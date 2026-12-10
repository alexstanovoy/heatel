//! Dota 2 fog-of-war sound opvar helpers over [`heatel::sound::ResolvedSoundEvent`].

use heatel::sound::ResolvedSoundEvent;

/// Authored controller settings for Dota's shared speech phonemes.
pub const PHONEME_TABLE_SOURCE: &str = "expressions/heroes/phonemes.txt";

/// Fog-of-war volume gating authored on a Dota 2 sound event or its operator stack.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct DotaFogOfWar {
    /// Whether the sound volume follows fog of war (`volume_use_FOW`).
    pub enabled: Option<bool>,
    /// Visibility check radius around the source in Source units (`volume_FOW_radius`).
    pub radius: Option<f32>,
}

/// Reads Dota 2's `volume_use_FOW` and `volume_FOW_radius` opvars from a resolved sound event.
pub fn fog_of_war(event: &ResolvedSoundEvent<'_>) -> DotaFogOfWar {
    DotaFogOfWar {
        enabled: event.flag("volume_use_FOW"),
        radius: event.number("volume_FOW_radius"),
    }
}

#[cfg(test)]
mod tests {
    use heatel::Budget;
    use heatel::kv3::Value;
    use heatel::sound::SoundEventGraph;

    use super::*;

    #[test]
    fn reads_fog_of_war_opvars_from_resolved_event_and_stack_defaults() {
        let mut graph = SoundEventGraph::default();
        let mut budget = Budget::default();
        graph
            .add_stacks(
                Value::object([(
                    "dota_src1_3d",
                    Value::object([(
                        "public",
                        Value::object([(
                            "operator_variables",
                            Value::object([
                                (
                                    "volume_use_FOW",
                                    Value::object([("value", Value::from("0.000000"))]),
                                ),
                                (
                                    "volume_FOW_radius",
                                    Value::object([("value", Value::from("250.0"))]),
                                ),
                            ]),
                        )]),
                    )]),
                )]),
                &mut budget,
            )
            .unwrap();
        graph
            .add_events(
                Value::object([
                    (
                        "Inherited.Event",
                        Value::object([("type", Value::from("dota_src1_3d"))]),
                    ),
                    (
                        "Override.Event",
                        Value::object([
                            ("type", Value::from("dota_src1_3d")),
                            ("volume_use_FOW", Value::Float(1.0)),
                            ("volume_FOW_radius", Value::Float(300.0)),
                        ]),
                    ),
                ]),
                &mut budget,
            )
            .unwrap();

        let inherited = graph.resolve("Inherited.Event").unwrap().unwrap();
        assert_eq!(
            fog_of_war(&inherited),
            DotaFogOfWar {
                enabled: Some(false),
                radius: Some(250.0),
            }
        );

        let overridden = graph.resolve("Override.Event").unwrap().unwrap();
        assert_eq!(
            fog_of_war(&overridden),
            DotaFogOfWar {
                enabled: Some(true),
                radius: Some(300.0),
            }
        );
    }
}
