use crate::kv3::{Document, Object, Value};

use super::{Field, Initializer, Operator, System};

fn operator(class: &str, members: &[(&str, Value)]) -> Operator {
    let mut function = Object::from([("_class", class)]);
    for (key, value) in members {
        function.insert(*key, value.clone());
    }
    let root = Object::from([("m_Operators", Value::from([function]))]);
    let mut system = System::from_document(&Document {
        format: [0; 16],
        root: root.into(),
    })
    .expect(class);
    assert_eq!(system.operators.len(), 1, "{class}");
    system.operators.remove(0).class
}

fn vector(values: [f32; 3]) -> Value {
    Value::from(values.map(Value::from).to_vec())
}

#[test]
fn oscillate_vector_simple_reads_rate_frequency_and_phase_of_the_status_effects() {
    let Operator::OscillateVectorSimple {
        field,
        rate,
        frequency,
        multiplier,
        offset,
    } = operator(
        "C_OP_OscillateVectorSimple",
        &[
            ("m_Rate", vector([5.0, 0.0, 0.0])),
            ("m_Frequency", vector([1.3, 1.0, 1.0])),
        ],
    )
    else {
        panic!("expected a simple vector oscillation");
    };
    assert_eq!(field, Field::POSITION, "no field names the position");
    assert_eq!(rate, [5.0, 0.0, 0.0]);
    assert_eq!(frequency, [1.3, 1.0, 1.0]);
    assert_eq!(multiplier, 2.0, "the multiplier's default");
    assert_eq!(offset, 0.5, "the offset's default");
}

#[test]
fn clamp_vector_reads_its_corners_and_field() {
    let Operator::ClampVector { field, min, max } = operator(
        "C_OP_ClampVector",
        &[
            ("m_nFieldOutput", 15.into()),
            ("m_vecOutputMin", vector([1.0, 0.1, -1.0])),
            ("m_vecOutputMax", vector([1.0, 2.0, -1.0])),
        ],
    ) else {
        panic!("expected a vector clamp");
    };
    assert_eq!(field, Field::HITBOX_OFFSET_POSITION);
    assert_eq!(min, [1.0, 0.1, -1.0]);
    assert_eq!(max, [1.0, 2.0, -1.0]);
}

#[test]
fn clamp_vector_defaults_to_the_unit_box_of_the_position() {
    let Operator::ClampVector { field, min, max } = operator("C_OP_ClampVector", &[]) else {
        panic!("expected a vector clamp");
    };
    assert_eq!(field, Field::POSITION);
    assert_eq!(min, [0.0; 3]);
    assert_eq!(max, [1.0; 3]);
}

#[test]
fn lerp_end_cap_vector_reads_its_target_and_time() {
    let Operator::LerpEndCapVector {
        field,
        output,
        lerp_time,
    } = operator(
        "C_OP_LerpEndCapVector",
        &[
            ("m_nFieldOutput", 22.into()),
            ("m_vecOutput", vector([0.0, 0.5, 1.0])),
            ("m_flLerpTime", 0.25f32.into()),
        ],
    )
    else {
        panic!("expected a vector end-cap lerp");
    };
    assert_eq!(field, Field::GLOW_RGB);
    assert_eq!(output, [0.0, 0.5, 1.0]);
    assert_eq!(lerp_time, 0.25);
}

#[test]
fn lerp_vector_reads_its_target_and_window() {
    let Operator::LerpVector {
        field,
        target,
        time,
    } = operator(
        "C_OP_LerpVector",
        &[
            ("m_nFieldOutput", 2.into()),
            ("m_vecOutput", vector([1.0, 2.0, 3.0])),
            ("m_flStartTime", 0.5f32.into()),
            ("m_flEndTime", 2.0f32.into()),
        ],
    )
    else {
        panic!("expected a vector lerp");
    };
    assert_eq!(field, Field::POSITION_PREVIOUS);
    assert_eq!(target, [1.0, 2.0, 3.0]);
    assert_eq!(time, [0.5, 2.0]);
}

#[test]
fn remap_control_point_to_vector_reads_as_an_operator_with_the_initializers_ranges() {
    let Operator::RemapTransformToVector(remap) = operator(
        "C_OP_RemapCPtoVector",
        &[
            ("m_nFieldOutput", 15.into()),
            ("m_vInputMin", vector([-1.0, -1.0, -1.0])),
            ("m_vInputMax", vector([2.0, 1.0, 2.0])),
            ("m_vOutputMin", vector([-1.0, 0.0, -1.0])),
            ("m_vOutputMax", vector([2.0, 1.0, 2.0])),
        ],
    ) else {
        panic!("expected a transform-to-vector remap");
    };
    assert_eq!(remap.field, Field::HITBOX_OFFSET_POSITION);
    assert_eq!(remap.input, [[-1.0; 3], [2.0, 1.0, 2.0]]);
    assert_eq!(remap.output, [[-1.0, 0.0, -1.0], [2.0, 1.0, 2.0]]);
}

#[test]
fn random_vector_component_reads_its_field_component_and_bounds() {
    let function = Object::from([
        ("_class", Value::from("C_INIT_RandomVectorComponent")),
        ("m_nFieldOutput", 21.into()),
        ("m_nComponent", 2.into()),
        ("m_flMin", 21.0f32.into()),
        ("m_flMax", 22.0f32.into()),
    ]);
    let root = Object::from([("m_Initializers", Value::from([function]))]);
    let mut system = System::from_document(&Document {
        format: [0; 16],
        root: root.into(),
    })
    .expect("a system with one initializer");
    let Initializer::RandomVectorComponent {
        field,
        component,
        min,
        max,
    } = system.initializers.remove(0).class
    else {
        panic!("expected a random vector component");
    };
    assert_eq!(field, Field::NORMAL);
    assert_eq!(component, 2);
    assert_eq!((min, max), (21.0, 22.0));
}
