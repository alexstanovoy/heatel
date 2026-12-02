//! Legacy and modern particle function inputs, texture dependencies and snapshot streams.

use super::{parsed, vrf};
use heatel::particle::{FloatInput, Initializer, Operator, Snapshot, System, VectorInput};

fn particle(fixture: &str) -> System {
    let bytes = vrf(fixture);
    System::read(&parsed(fixture, &bytes))
        .unwrap_or_else(|error| panic!("{fixture}: particle importer: {error}"))
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_particle_legacy_basic_movement_retains_authored_drag() {
    let system = particle("explosion_barrel_kv0_lz4.vpcf_c");
    assert!(
        system.operators.iter().any(|op| matches!(
            op.class,
            Operator::BasicMovement {
                drag: FloatInput::Literal(0.5),
                ..
            }
        )),
        "legacy BasicMovement drag must remain 0.5"
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_particle_legacy_age_noise_literal_range_and_scales() {
    let system = particle("explosion_barrel_kv0_lz4.vpcf_c");
    assert!(
        system.initializers.iter().any(|initializer| matches!(
            initializer.class,
            Initializer::AgeNoise {
                absolute: true,
                age_max: 0.0005,
                scale: 10.0,
                scale_location: 10.0,
                ..
            }
        )),
        "legacy age noise must retain absolute mode, age maximum and temporal/spatial scale"
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_particle_velocity_noise_preserves_authored_vector_range() {
    let system = particle("vent_impact_dust_02.vpcf_c");
    assert!(
        system.initializers.iter().any(|initializer| matches!(
            initializer.class,
            Initializer::InitialVelocityNoise {
                min: VectorInput::Literal([-25.0, -25.0, -20.0]),
                max: VectorInput::Literal([25.0, 25.0, -40.0]),
                scale: FloatInput::Literal(2.0),
                ..
            }
        )),
        "initial velocity noise must retain its per-axis limits"
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_particle_legacy_lifetime_operator_recognizes_valve_spelling() {
    let fixture = "explosion_barrel_kv0_lz4.vpcf_c";
    let system = particle(fixture);
    assert!(
        !system
            .unsupported_classes()
            .contains(&"C_INIT_RandomLifeTime"),
        "{fixture}: Valve's C_INIT_RandomLifeTime initializer became Unsupported"
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_particle_legacy_spelling_random_radius_retains_initializer() {
    let fixture = "sequence_test.vpcf_c";
    let system = particle(fixture);
    assert!(
        !system
            .unsupported_classes()
            .contains(&"C_INIT_RandomRadius"),
        "{fixture}: Valve's C_INIT_RandomRadius initializer became Unsupported"
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_particle_alyx_snapshot_accepts_numeric_string_field_index() {
    let fixture = "explosion_flashbang.vpcf_c";
    let system = particle(fixture);
    assert!(
        !system
            .unsupported_classes()
            .contains(&"C_INIT_InitFromCPSnapshot"),
        "{fixture}: snapshot initializer's numeric string field index 0 identifies position"
    );
    assert_eq!(system.children.len(), 4);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_particle_child_dependencies_preserve_authored_order() {
    let system = particle("plaster_impact_fx.vpcf_c");
    let paths: Vec<_> = system
        .children
        .iter()
        .map(|child| child.path.as_str())
        .collect();
    assert_eq!(
        paths,
        [
            "particles/cavehead/plaster_impact_smoke.vpcf",
            "particles/cavehead/plaster_impact_pieces.vpcf",
        ]
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_particle_snapshot_position_and_normal_streams() {
    let fixture = "test.vsnap_c";
    let bytes = vrf(fixture);
    let snapshot = Snapshot::read(&parsed(fixture, &bytes)).expect("test snapshot payload");
    let Snapshot::Points { positions, normals } = snapshot else {
        panic!("{fixture}: expected position and normal streams, received {snapshot:?}");
    };
    assert_eq!(positions.len(), 1142);
    assert_eq!(positions[0], [51.884594, 101.1508, 28.812689]);
    let normals = normals.expect("authored normal stream");
    assert_eq!(normals.len(), positions.len());
    assert!(normals.iter().flatten().all(|value| value.is_finite()));
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_particle_artifact_rend_armor_preserves_sound_renderer_event() {
    let root = super::data("snd_rend_armor.vpcf_c");
    let renderers = root
        .get("m_Renderers")
        .and_then(heatel::kv3::Value::as_array)
        .expect("Artifact particle renderers");
    assert_eq!(renderers.len(), 1);
    assert_eq!(
        renderers[0]
            .get("_class")
            .and_then(heatel::kv3::Value::as_str),
        Some("C_OP_RenderSound")
    );
    assert_eq!(
        renderers[0]
            .get("m_pszSoundName")
            .and_then(heatel::kv3::Value::as_str),
        Some("DCG_Spell.RendArmor")
    );
}
