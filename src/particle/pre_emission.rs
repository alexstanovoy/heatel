//! Pre-emission operators: what a system does to its control points and itself each step,
//! before it emits.

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::coords::{max_ordered, min_ordered};
use crate::error::Result;

use super::function::FadeTimeModifiers;
use super::input::{FloatInput, Mapping, VectorInput};
use super::read::Obj;
use super::transform::{ControlPoint, Transform};

/// A pre-emission operator class.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub enum PreEmission {
    /// `C_OP_SetControlPointPositions`: four control points placed in a head control point's
    /// frame (or the world's).
    SetControlPointPositions(Box<ControlPointPositions>),
    /// `C_OP_StopAfterCPDuration`: the system stops emitting once it is older than a duration.
    StopAfterDuration {
        /// The duration.
        duration: FloatInput,
        /// Its particles go at once.
        destroy: bool,
        /// Its end cap plays.
        play_end_cap: bool,
    },
    /// `C_OP_HSVShiftToCP`: the hue, saturation and value shift of a colour control point from
    /// the system's own colour, into a control point.
    HsvShiftToCp {
        /// The control point of the colour (0..255 per channel).
        color: ControlPoint,
        /// The control point whose X enables the shift.
        enable: ControlPoint,
        /// The control point the shift goes to.
        output: ControlPoint,
        /// The system's own colour, 0..1.
        default_color: [f32; 3],
    },
    /// `C_OP_SetSingleControlPointPosition`: a control point placed in a transform's frame.
    SetSingleControlPointPosition {
        /// The control point placed.
        control_point: ControlPoint,
        /// Where, in the transform's frame.
        position: VectorInput,
        /// The frame.
        transform: Transform,
        /// Only in the first step.
        set_once: bool,
    },
    /// `C_OP_SetControlPointFieldToScalarExpression`: a component of a control point from two
    /// numbers and an expression.
    SetControlPointFieldToScalarExpression(Box<ScalarExpressionToCp>),
    /// `C_OP_DistanceBetweenCPsToCP`: a component of a control point from the distance between
    /// two others.
    DistanceBetweenCpsToCp(Box<DistanceBetweenCps>),
    /// `C_OP_SetParentControlPointsToChildCP`: a control point of each child of a group from one
    /// of the system's control points each, in order.
    SetParentControlPointsToChildCp {
        /// The children's group.
        group: i32,
        /// The control point set on each child.
        child_control_point: ControlPoint,
        /// How many children at most.
        count: u8,
        /// The system's control point the first child takes (the next takes the one after).
        first_source: ControlPoint,
        /// The orientation is taken too.
        orientation: bool,
    },
    /// `C_OP_SelectivelyEnableChildren`: only `count` children of a group run, from the
    /// `first_child`-th of the group on (the children are counted in the order the system lists
    /// them). A system that holds a child per item chooses by a control point which one the
    /// game's item uses.
    SelectivelyEnableChildren {
        /// The children's group.
        group: i32,
        /// The first child that runs, counted from zero within the group.
        first_child: FloatInput,
        /// How many children run.
        count: FloatInput,
        /// A child that stops plays its end cap.
        play_end_cap: bool,
        /// A child that stops takes its particles with it.
        destroy_immediately: bool,
    },
    /// `C_OP_SetCPOrientationToPointAtCP`: a control point turned to face another.
    SetCpOrientationToPointAtCp {
        /// The control point faced.
        input: ControlPoint,
        /// The control point turned.
        output: ControlPoint,
        /// How far it turns each step, 0..1.
        interpolation: FloatInput,
        /// Only on the ground plane.
        flat: bool,
        /// Its side axes from a perpendicular that holds when it faces straight up or down.
        avoid_singularity: bool,
        /// Away from the control point rather than at it.
        point_away: bool,
    },
    /// `C_OP_SetControlPointFromObjectScale`: the bound object's scale in an output position.
    SetControlPointFromObjectScale {
        /// The control point bound to an object (none: scale one).
        input: ControlPoint,
        /// The control point whose position receives the scale in each component.
        output: ControlPoint,
    },
    /// A class this crate does not read.
    Unsupported(String),
    /// `C_OP_SetControlPointToCenter`: a point at the system's last bounds or live mean.
    SetControlPointToCenter {
        /// The point to write.
        control_point: ControlPoint,
        /// A world-space offset from the centre.
        offset: [f32; 3],
        /// Average live positions instead of using the last calculated bounds.
        average: bool,
        /// Which ancestor starts the write down the system tree.
        target: ParentSet,
    },
    /// `C_OP_RemapCPtoCP`: a control-point component remapped into another control point.
    RemapControlPoint(Box<ControlPointRemap>),
    /// `C_OP_SetControlPointOrientation`: orient a control point in a reference frame.
    SetControlPointOrientation {
        /// The control point to orient.
        control_point: ControlPoint,
        /// The control point whose frame supplies the reference.
        head: ControlPoint,
        /// Pitch, yaw and roll in degrees at either end of the range.
        rotation: [[f32; 3]; 2],
        /// How far to move toward the target orientation.
        interpolation: FloatInput,
        /// The reference frame is world space.
        world: bool,
        /// Pick a rotation between the two ends.
        randomize: bool,
        /// Set the rotation once.
        set_once: bool,
    },
    /// `C_OP_RemapSpeedtoCP`: write a remapped control point speed into a component.
    RemapSpeedToCp(Box<SpeedToCp>),
}

/// `C_OP_RemapSpeedtoCP`'s parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct SpeedToCp {
    /// The moving control point.
    pub input: ControlPoint,
    /// The destination control point, if set.
    pub output: Option<ControlPoint>,
    /// The destination's component.
    pub component: VectorComponent,
    /// The speed interval.
    pub input_range: [f32; 2],
    /// The mapped interval.
    pub output_range: [f32; 2],
    /// Use the change in velocity instead of speed.
    pub use_delta_velocity: bool,
    /// Time offset and scale for the operator's fades.
    pub fade_time: FadeTimeModifiers,
}

/// A component of a three-dimensional control-point position.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum VectorComponent {
    /// First coordinate.
    #[default]
    X,
    /// Second coordinate.
    Y,
    /// Third coordinate.
    Z,
}

/// The reader's defaults for a remap the file leaves out: control point 0's first component onto
/// itself over 0 to 1, at once. A `#[non_exhaustive]` value is built from this and its fields set.
impl Default for ControlPointRemap {
    fn default() -> Self {
        Self {
            input: ControlPoint::default(),
            output: ControlPoint::default(),
            input_component: VectorComponent::X,
            output_component: VectorComponent::X,
            input_range: [0.0, 1.0],
            output_range: [0.0, 1.0],
            interpolation: 1.0,
            derivative: false,
        }
    }
}

impl VectorComponent {
    /// Its index in a three-dimensional position.
    pub const fn index(self) -> usize {
        match self {
            Self::X => 0,
            Self::Y => 1,
            Self::Z => 2,
        }
    }

    pub(super) fn read(obj: &Obj<'_>, key: &str) -> Result<Self> {
        Ok([Self::X, Self::Y, Self::Z][obj.int_in(key, 0, 0, 2)? as usize])
    }
}

/// A component remap, clamped to the declared range and interpolated per update.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct ControlPointRemap {
    /// Control point read.
    pub input: ControlPoint,
    /// Control point written.
    pub output: ControlPoint,
    /// Component read, including the existing output value used for interpolation.
    pub input_component: VectorComponent,
    /// Component written.
    pub output_component: VectorComponent,
    #[cfg_attr(
        feature = "serde",
        serde(deserialize_with = "super::read::finite_array")
    )]
    /// Clamped input interval.
    pub input_range: [f32; 2],
    #[cfg_attr(
        feature = "serde",
        serde(deserialize_with = "super::read::finite_array")
    )]
    /// Mapped output interval.
    pub output_range: [f32; 2],
    /// A per-update interpolation coefficient, clamped to 0..=1.
    #[cfg_attr(feature = "serde", serde(deserialize_with = "super::read::finite"))]
    pub interpolation: f32,
    /// Remap the input's change per second instead of its current value.
    pub derivative: bool,
}

/// Where a control-point position write starts (`ParticleParentSetMode_t`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub enum ParentSet {
    /// This system and its descendants.
    #[default]
    Own,
    /// Its immediate parent (or this system at the root) and that parent's descendants.
    Parent,
    /// The root and the whole tree below it.
    Root,
}

impl ParentSet {
    fn read(obj: &Obj<'_>) -> Result<Self> {
        const TABLE: [(&str, ParentSet); 3] = [
            ("PARTICLE_SET_PARENT_NO", ParentSet::Own),
            ("PARTICLE_SET_PARENT_IMMEDIATE", ParentSet::Parent),
            ("PARTICLE_SET_PARENT_ROOT", ParentSet::Root),
        ];
        obj.choice_of("m_nSetParent", &TABLE, 0)
    }
}

/// How two numbers make one (`ScalarExpressionType_t`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub enum ScalarExpression {
    /// None: 0.
    Uninitialized,
    /// The first plus the second.
    #[default]
    Add,
    /// The first less the second.
    Subtract,
    /// Their product.
    Multiply,
    /// The first over the second.
    Divide,
    /// The first.
    Input1,
    /// The smaller.
    Min,
    /// The larger.
    Max,
    /// The first modulo the second.
    Mod,
    /// 1 when they are equal, else 0.
    Equal,
    /// 1 when the first is the larger, else 0.
    Greater,
    /// 1 when the first is the smaller, else 0.
    Less,
}

impl ScalarExpression {
    const TABLE: [(&str, Self); 12] = [
        ("SCALAR_EXPRESSION_UNINITIALIZED", Self::Uninitialized),
        ("SCALAR_EXPRESSION_ADD", Self::Add),
        ("SCALAR_EXPRESSION_SUBTRACT", Self::Subtract),
        ("SCALAR_EXPRESSION_MUL", Self::Multiply),
        ("SCALAR_EXPRESSION_DIVIDE", Self::Divide),
        ("SCALAR_EXPRESSION_INPUT_1", Self::Input1),
        ("SCALAR_EXPRESSION_MIN", Self::Min),
        ("SCALAR_EXPRESSION_MAX", Self::Max),
        ("SCALAR_EXPRESSION_MOD", Self::Mod),
        ("SCALAR_EXPRESSION_EQUAL", Self::Equal),
        ("SCALAR_EXPRESSION_GT", Self::Greater),
        ("SCALAR_EXPRESSION_LT", Self::Less),
    ];

    fn read(obj: &Obj<'_>) -> Result<Self> {
        // The numeric form counts from -1 (uninitialized).
        match obj.get("m_nExpression").and_then(|v| v.as_i64()) {
            Some(n) => Ok(Self::TABLE[(n.clamp(-1, 10) + 1) as usize].1),
            None => obj.choice_of("m_nExpression", &Self::TABLE, 1),
        }
    }

    /// The expression of `a` and `b`; a quotient or remainder by 0 is 0.
    pub fn evaluate(self, a: f32, b: f32) -> f32 {
        let flag = |c: bool| f32::from(u8::from(c));
        match self {
            Self::Uninitialized => 0.0,
            Self::Add => a + b,
            Self::Subtract => a - b,
            Self::Multiply => a * b,
            Self::Divide if b != 0.0 => a / b,
            Self::Mod if b != 0.0 => a % b,
            Self::Divide | Self::Mod => 0.0,
            Self::Input1 => a,
            Self::Min | Self::Max if b.is_nan() => a,
            Self::Min | Self::Max if a.is_nan() => b,
            Self::Min => min_ordered(a, b),
            Self::Max => max_ordered(a, b),
            Self::Equal => flag(a == b),
            Self::Greater => flag(a > b),
            Self::Less => flag(a < b),
        }
    }
}

/// `C_OP_SetControlPointFieldToScalarExpression`'s parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct ScalarExpressionToCp {
    /// How the inputs make the value.
    pub expression: ScalarExpression,
    /// The first input.
    pub input1: FloatInput,
    /// The second input.
    pub input2: FloatInput,
    /// The value's mapping, if any.
    pub output_remap: Option<Mapping>,
    /// The control point written.
    pub control_point: ControlPoint,
    /// Its component (none: nothing is written).
    pub component: Option<u8>,
    /// How far the component moves to the value, 0..1.
    pub interpolation: FloatInput,
}

/// `C_OP_DistanceBetweenCPsToCP`'s parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct DistanceBetweenCps {
    /// One end.
    pub start: ControlPoint,
    /// The other.
    pub end: ControlPoint,
    /// The control point written.
    pub output: ControlPoint,
    /// Its component.
    pub component: u8,
    /// The distances mapped.
    pub input: [f32; 2],
    /// To these values, clamped.
    pub output_range: [f32; 2],
    /// Only once.
    pub set_once: bool,
}

/// `C_OP_SetControlPointPositions`' parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct ControlPointPositions {
    /// The control points and their places, in order (a later one wins).
    pub points: [(ControlPoint, [f32; 3]); 4],
    /// Only in the first step.
    pub set_once: bool,
    /// The places are in the world's frame.
    pub world: bool,
    /// The control point whose frame they are in.
    pub head: ControlPoint,
    /// They take the head's orientation.
    pub orient: bool,
}

impl PreEmission {
    pub(super) fn read(class: &str, obj: &Obj<'_>) -> Result<Self> {
        Ok(match class {
            "C_OP_RemapCPtoCP" => Self::RemapControlPoint(Box::new(ControlPointRemap {
                input: obj.control_point("m_nInputControlPoint", 0)?,
                output: obj.control_point("m_nOutputControlPoint", 0)?,
                input_component: VectorComponent::read(obj, "m_nInputField")?,
                output_component: VectorComponent::read(obj, "m_nOutputField")?,
                input_range: obj.float_pair("m_flInputMin", 0.0, "m_flInputMax", 1.0)?,
                output_range: obj.float_pair("m_flOutputMin", 0.0, "m_flOutputMax", 1.0)?,
                interpolation: obj.float("m_flInterpRate", 1.0)?,
                derivative: obj.bool("m_bDerivative", false)?,
            })),
            "C_OP_SetControlPointToCenter" => Self::SetControlPointToCenter {
                control_point: obj.control_point("m_nCP1", 1)?,
                offset: obj.vec3("m_vecCP1Pos", [0.0; 3])?,
                average: obj.bool("m_bUseAvgParticlePos", false)?,
                target: ParentSet::read(obj)?,
            },
            "C_OP_SetControlPointPositions" => {
                let point = |n: u8, place: [f32; 3]| -> Result<(ControlPoint, [f32; 3])> {
                    Ok((
                        obj.control_point(&format!("m_nCP{n}"), n)?,
                        obj.vec3(&format!("m_vecCP{n}Pos"), place)?,
                    ))
                };
                Self::SetControlPointPositions(Box::new(ControlPointPositions {
                    points: [
                        point(1, [128.0, 0.0, 0.0])?,
                        point(2, [0.0, 128.0, 0.0])?,
                        point(3, [-128.0, 0.0, 0.0])?,
                        point(4, [0.0, -128.0, 0.0])?,
                    ],
                    set_once: obj.bool("m_bSetOnce", false)?,
                    world: obj.bool("m_bUseWorldLocation", false)?,
                    head: obj.control_point("m_nHeadLocation", 0)?,
                    orient: obj.bool("m_bOrient", false)?,
                }))
            }
            "C_OP_SetControlPointFromObjectScale" => Self::SetControlPointFromObjectScale {
                input: obj.control_point("m_nCPInput", 0)?,
                output: obj.control_point("m_nCPOutput", 1)?,
            },
            "C_OP_StopAfterCPDuration" => Self::StopAfterDuration {
                duration: FloatInput::read(obj, "m_flDuration", 1.0)?,
                destroy: obj.bool("m_bDestroyImmediately", false)?,
                play_end_cap: obj.bool("m_bPlayEndCap", true)?,
            },
            "C_OP_HSVShiftToCP" => Self::HsvShiftToCp {
                color: obj.control_point("m_nColorCP", 60)?,
                enable: obj.control_point("m_nColorGemEnableCP", 61)?,
                output: obj.control_point("m_nOutputCP", 62)?,
                default_color: obj.color("m_DefaultHSVColor", [1.0; 3])?,
            },
            "C_OP_SetSingleControlPointPosition" => Self::SetSingleControlPointPosition {
                control_point: obj.control_point("m_nCP1", 1)?,
                position: VectorInput::read(obj, "m_vecCP1Pos", [128.0, 0.0, 0.0])?,
                // Before `vpcf57` the frame was the control point `m_nHeadLocation`, or the
                // world's.
                transform: if !obj.has("m_transformInput")
                    && obj.bool("m_bUseWorldLocation", false)?
                {
                    Transform::Identity
                } else {
                    Transform::read_member(obj, "m_transformInput", "m_nHeadLocation", true)?
                },
                set_once: obj.bool("m_bSetOnce", false)?,
            },
            "C_OP_SetControlPointFieldToScalarExpression" => {
                let component = obj.int("m_nOutVectorField", 0)?;
                Self::SetControlPointFieldToScalarExpression(Box::new(ScalarExpressionToCp {
                    expression: ScalarExpression::read(obj)?,
                    input1: FloatInput::read(obj, "m_flInput1", 0.0)?,
                    input2: FloatInput::read(obj, "m_flInput2", 0.0)?,
                    output_remap: obj
                        .object("m_flOutputRemap")?
                        .map(|remap| Mapping::read(&remap))
                        .transpose()?,
                    control_point: obj.control_point("m_nOutputCP", 2)?,
                    component: u8::try_from(component).ok().filter(|c| *c <= 2),
                    interpolation: FloatInput::read(obj, "m_flInterpolation", 1.0)?,
                }))
            }
            // A line of sight trace, or a value set on a parent or the root, is not read.
            "C_OP_DistanceBetweenCPsToCP"
                if !obj.bool("m_bLOS", false)?
                    && obj
                        .str("m_nSetParent")?
                        .is_none_or(|p| p == "PARTICLE_SET_PARENT_NO") =>
            {
                Self::DistanceBetweenCpsToCp(Box::new(DistanceBetweenCps {
                    start: obj.control_point("m_nStartCP", 0)?,
                    end: obj.control_point("m_nEndCP", 1)?,
                    output: obj.control_point("m_nOutputCP", 2)?,
                    component: obj.int_clamped("m_nOutputCPField", 0, 0, 2)? as u8,
                    input: obj.float_pair("m_flInputMin", 0.0, "m_flInputMax", 128.0)?,
                    output_range: obj.float_pair("m_flOutputMin", 0.0, "m_flOutputMax", 1.0)?,
                    set_once: obj.bool("m_bSetOnce", false)?,
                }))
            }
            "C_OP_SetParentControlPointsToChildCP" => {
                let first = obj.control_point("m_nFirstSourcePoint", 0)?;
                Self::SetParentControlPointsToChildCp {
                    group: obj.int_in("m_nChildGroupID", 0, -1, 1 << 16)? as i32,
                    child_control_point: obj.control_point("m_nChildControlPoint", 0)?,
                    // No more than the control points from the first source on.
                    count: obj
                        .int_clamped("m_nNumControlPoints", 1, 0, 64)?
                        .min(64 - first.index() as i64) as u8,
                    first_source: first,
                    orientation: obj.bool("m_bSetOrientation", false)?,
                }
            }
            "C_OP_SelectivelyEnableChildren" => Self::SelectivelyEnableChildren {
                group: obj.int_in("m_nChildGroupID", 0, -1, 1 << 16)? as i32,
                first_child: FloatInput::read(obj, "m_nFirstChild", 0.0)?,
                count: FloatInput::read(obj, "m_nNumChildrenToEnable", 1.0)?,
                play_end_cap: obj.bool("m_bPlayEndcapOnStop", false)?,
                destroy_immediately: obj.bool("m_bDestroyImmediately", false)?,
            },
            "C_OP_SetCPOrientationToPointAtCP" => Self::SetCpOrientationToPointAtCp {
                input: obj.control_point("m_nInputCP", 1)?,
                output: obj.control_point("m_nOutputCP", 0)?,
                interpolation: FloatInput::read(obj, "m_flInterpolation", 1.0)?,
                flat: obj.bool("m_b2DOrientation", false)?,
                avoid_singularity: obj.bool("m_bAvoidSingularity", false)?,
                point_away: obj.bool("m_bPointAway", false)?,
            },
            "C_OP_SetControlPointOrientation" => Self::SetControlPointOrientation {
                control_point: obj.control_point("m_nCP", 1)?,
                head: obj.control_point("m_nHeadLocation", 0)?,
                rotation: [
                    obj.vec3("m_vecRotation", [0.0; 3])?,
                    obj.vec3("m_vecRotationB", [0.0; 3])?,
                ],
                interpolation: FloatInput::read(obj, "m_flInterpolation", 1.0)?,
                world: obj.bool("m_bUseWorldLocation", false)?,
                randomize: obj.bool("m_bRandomize", false)?,
                set_once: obj.bool("m_bSetOnce", false)?,
            },
            "C_OP_RemapSpeedtoCP" => Self::RemapSpeedToCp(Box::new(SpeedToCp {
                input: obj.control_point("m_nInControlPointNumber", 0)?,
                output: obj.optional_control_point("m_nOutControlPointNumber", -1)?,
                component: VectorComponent::read(obj, "m_nField")?,
                input_range: obj.float_pair("m_flInputMin", 0.0, "m_flInputMax", 1.0)?,
                output_range: obj.float_pair("m_flOutputMin", 0.0, "m_flOutputMax", 1.0)?,
                use_delta_velocity: obj.bool("m_bUseDeltaV", false)?,
                fade_time: FadeTimeModifiers::read(obj)?,
            })),
            other => Self::Unsupported(other.to_owned()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::ScalarExpression;
    use crate::kv3::{Object, Value};
    use crate::particle::read::Obj;

    #[test]
    fn scalar_extrema_order_signed_zeros_and_ignore_a_single_nan() {
        let zeros = [(0.0, -0.0), (-0.0, 0.0)];
        for (expression, expected) in [
            (ScalarExpression::Min, -0.0f32),
            (ScalarExpression::Max, 0.0f32),
        ] {
            for (a, b) in std::hint::black_box(zeros) {
                assert_eq!(expression.evaluate(a, b).to_bits(), expected.to_bits());
            }
            assert_eq!(expression.evaluate(f32::NAN, 1.0), 1.0);
            assert_eq!(expression.evaluate(1.0, f32::NAN), 1.0);
        }
    }

    #[test]
    fn scalar_expression_clamps_extreme_i64_values_without_overflow() {
        for (raw, expected) in [
            (i64::MIN, ScalarExpression::Uninitialized),
            (-1, ScalarExpression::Uninitialized),
            (0, ScalarExpression::Add),
            (10, ScalarExpression::Less),
            (i64::MAX, ScalarExpression::Less),
        ] {
            let mut map = Object::new();
            map.insert("m_nExpression".to_owned(), Value::Int(raw));
            let value = Value::Object(map);
            let obj = Obj::new(&value).unwrap();
            assert_eq!(ScalarExpression::read(&obj).unwrap(), expected);
        }
    }
}
