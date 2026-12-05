//! Initializers: what a particle starts with.

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::error::{Result, malformed};

use super::field::{Field, SetMethod};
use super::input::{Bias, BiasKind, FloatInput, VectorInput};
use super::models::{OnModel, set_name};
use super::noise::CreationNoise;
use super::path::SequentialPath;
use super::read::{MAX_CONTROL_POINT, MAX_NAME, Obj, WHAT};
use super::transform::{ControlPoint, Transform};

/// The format that turned the local speed of `C_INIT_CreateWithinSphereTransform` around its Y
/// axis (`vpcf62`): older files have it mirrored.
const LOCAL_SPEED_FLIP: u32 = 62;

/// An initializer class.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub enum Initializer {
    /// `C_INIT_InitFloat`: an attribute from an input.
    InitFloat {
        /// The attribute.
        field: Field,
        /// The value.
        value: FloatInput,
        /// How it is written.
        set_method: SetMethod,
        /// How far the attribute moves to it, 0..1.
        strength: FloatInput,
    },
    /// `C_INIT_RadiusFromCPObject`: the radius starts at the bound object's model scale.
    RadiusFromCpObject {
        /// The control point whose object supplies the scale.
        control_point: ControlPoint,
    },
    /// `C_INIT_RandomColor`: a colour between two.
    RandomColor {
        /// One end.
        min: [f32; 3],
        /// The other end.
        max: [f32; 3],
        /// The attribute.
        field: Field,
    },
    /// `C_INIT_RandomSequence`: a sprite sheet sequence.
    RandomSequence {
        /// The lowest.
        min: i32,
        /// The highest.
        max: i32,
        /// In a shuffled order rather than at random.
        shuffle: bool,
        /// In order rather than at random.
        linear: bool,
    },
    /// `C_INIT_RandomYawFlip`: the yaw turned half around for a share of the particles.
    RandomYawFlip {
        /// The share.
        percent: f32,
    },
    /// `C_INIT_RandomVectorComponent`: one component of a vector attribute drawn between two
    /// values.
    RandomVectorComponent {
        /// The attribute.
        field: Field,
        /// The component: 0..2 for X, Y, Z.
        component: u8,
        /// The least value.
        min: f32,
        /// The largest value.
        max: f32,
    },
    /// `C_INIT_CreateWithinSphere(Transform)`: a position in a shell about a transform and a
    /// velocity out of it.
    CreateWithinSphere(Box<Sphere>),
    /// `C_INIT_PositionOffset`: the position moved by a random offset.
    PositionOffset {
        /// The offset's low corner.
        min: VectorInput,
        /// The offset's high corner.
        max: VectorInput,
        /// Whose orientation turns it.
        transform: Transform,
        /// In the transform's frame.
        local: bool,
        /// Times the radius.
        proportional: bool,
    },
    /// `C_INIT_InitialVelocityNoise`: a velocity from noise at the particle's place and time.
    InitialVelocityNoise {
        /// The velocity's low corner.
        min: VectorInput,
        /// The velocity's high corner.
        max: VectorInput,
        /// Noise frequency in time.
        scale: FloatInput,
        /// Noise frequency in space.
        scale_location: FloatInput,
        /// Time offset.
        offset: FloatInput,
        /// Place offset.
        offset_location: VectorInput,
        /// Components taken as absolute values.
        absolute: [bool; 3],
        /// Components taken as inverted absolute values.
        absolute_inverted: [bool; 3],
        /// Whose orientation turns it.
        transform: Transform,
        /// A velocity per step rather than per second.
        ignore_dt: bool,
    },
    /// `C_INIT_VelocityRandom`: a random velocity in a control point's frame plus a random speed.
    VelocityRandom {
        /// The local velocity's low corner.
        local_min: VectorInput,
        /// The local velocity's high corner.
        local_max: VectorInput,
        /// The speed in a random direction, low end.
        speed_min: FloatInput,
        /// High end.
        speed_max: FloatInput,
        /// The frame's control point.
        control_point: ControlPoint,
        /// A velocity per step rather than per second.
        ignore_dt: bool,
    },
    /// `C_INIT_RingWave`: positions on a ring about a transform, moving out of it.
    RingWave(Box<Ring>),
    /// `C_INIT_RemapParticleCountToScalar`: an attribute from the particle's number.
    RemapParticleCountToScalar {
        /// The attribute.
        field: Field,
        /// The numbers mapped.
        input: [i64; 2],
        /// To these values.
        output: [f32; 2],
        /// Only numbers within the input.
        active_range: bool,
        /// Counted from the end.
        invert: bool,
        /// The count starts over past the input's end.
        wrap: bool,
        /// A bias of the output (0.5 none).
        bias: f32,
        /// How it is written.
        set_method: SetMethod,
    },
    /// `C_INIT_AgeNoise`: the particle starts aged, by noise.
    AgeNoise {
        /// Absolute noise.
        absolute: bool,
        /// Inverted absolute noise.
        absolute_inverted: bool,
        /// Time offset.
        offset: f32,
        /// The share of its life, low end.
        age_min: f32,
        /// High end.
        age_max: f32,
        /// Noise frequency in time.
        scale: f32,
        /// Noise frequency in space.
        scale_location: f32,
        /// Place offset.
        offset_location: [f32; 3],
    },
    /// `C_INIT_InheritVelocity`: the velocity of a control point.
    InheritVelocity {
        /// The control point.
        control_point: ControlPoint,
        /// Times this.
        scale: f32,
    },
    /// `C_INIT_InitVec`: a vector attribute from an input.
    InitVec {
        /// The attribute.
        field: Field,
        /// The value.
        value: VectorInput,
        /// How it is written.
        set_method: SetMethod,
        /// Normalized.
        normalized: bool,
        /// A position written to the previous position too.
        write_previous: bool,
    },
    /// `C_INIT_PositionPlaceOnGround`: the position moved along a trace to the ground.
    PositionPlaceOnGround(Box<PlaceOnGround>),
    /// `C_INIT_PositionWarp`: the position scaled in a control point's frame.
    PositionWarp(Box<Warp>),
    /// `C_INIT_VelocityFromCP`: a velocity a control point gives.
    VelocityFromCp {
        /// The velocity.
        velocity: VectorInput,
        /// Whose orientation turns it.
        transform: Transform,
        /// Times this.
        scale: f32,
        /// Only its direction.
        direction_only: bool,
    },
    /// `C_INIT_DistanceToCPInit`: an attribute from the distance to a control point.
    DistanceToCp(Box<DistanceToCp>),
    /// `C_INIT_Orient2DRelToCP`: an angle facing away from a control point on the ground
    /// plane.
    Orient2dRelToCp {
        /// The control point.
        control_point: ControlPoint,
        /// The attribute.
        field: Field,
        /// Added to the angle, in degrees.
        offset_degrees: f32,
    },
    /// `C_INIT_CreateFromParentParticles`: the position of one of the parent system's
    /// particles.
    CreateFromParentParticles {
        /// The share of the parent's velocity kept.
        velocity_scale: f32,
        /// Parent particles between one particle and the next.
        increment: f32,
        /// A parent particle at random rather than in order.
        random: bool,
        /// The seed of the random choice (0 the system's).
        random_seed: i32,
        /// The position at the particle's moment within the step rather than at its end.
        sub_frame: bool,
    },
    /// `C_INIT_SetHitboxToModel`: a place on the model at a control point.
    SetHitboxToModel(Box<Hitbox>),
    /// `C_INIT_CreateSequentialPath` and `C_INIT_CreateSequentialPathV2`: positions one after
    /// another along a path. The count and the distance are kept as the file gives them, a
    /// fractional, negative or huge value included: the consumer clamps.
    CreateSequentialPath(Box<SequentialPath>),
    /// `C_INIT_CreateWithinBox`: a position in a box about a control point.
    CreateWithinBox(Box<WithinBox>),
    /// `C_INIT_CreateInEpitrochoid`: a position on an epitrochoid (the curve a point of a
    /// circle rolling around another draws) by the particle's moment or number.
    CreateInEpitrochoid(Box<Epitrochoid>),
    /// `C_INIT_CreationNoise`: an attribute from noise at the particle's place and moment.
    CreationNoise(Box<CreationNoise>),
    /// `C_INIT_RandomSecondSequence`: a second sprite sheet sequence at random.
    RandomSecondSequence {
        /// The lowest.
        min: i32,
        /// The highest.
        max: i32,
    },
    /// `C_INIT_RemapTransformToVector` (`C_INIT_RemapCPtoVector` before `vpcf46`): a vector
    /// attribute from a transform's position, remapped per axis.
    RemapTransformToVector(Box<TransformToVector>),
    /// `C_INIT_NormalAlignToCP`: the normal along an axis of a transform.
    NormalAlignToCp {
        /// The transform.
        transform: Transform,
        /// Its axis: 0..2 X, Y, Z, 3..5 the same negated.
        axis: u8,
    },
    /// `C_INIT_InheritFromParentParticles`: an attribute from one of the parent system's
    /// particles.
    InheritFromParentParticles {
        /// The copy's scale.
        scale: f32,
        /// The attribute.
        field: Field,
        /// Parent particles between one particle and the next.
        increment: i32,
        /// A parent particle at random rather than in order.
        random: bool,
        /// The seed of the random choice (0 the system's).
        random_seed: i32,
        /// The parent particle's index and number are written (behaviour version 9 on).
        write_parent: bool,
    },
    /// `C_INIT_RemapInitialDirectionToTransformToVector`
    /// (`C_INIT_RemapInitialDirectionToCPToVector` before `vpcf47`): a vector attribute from
    /// the direction from a transform to the particle, turned about an axis.
    RemapInitialDirectionToTransformToVector {
        /// The transform.
        transform: Transform,
        /// The attribute.
        field: Field,
        /// Times this.
        scale: f32,
        /// The turn, in degrees.
        offset_rotation_degrees: f32,
        /// The axis of the turn.
        offset_axis: [f32; 3],
        /// Of unit length.
        normalize: bool,
    },
    /// `C_INIT_CreateOnModel`: a position in the hitboxes of the model a control point carries.
    CreateOnModel(Box<OnModel>),
    /// `C_INIT_StatusEffect`: hero material status-effect parameters.
    StatusEffect(Box<StatusEffectInit>),
    /// `C_INIT_SequenceFromCP`: the sprite sheet sequence from the components of a control
    /// point, which spell a message. The particles of one batch take the component with the
    /// highest index that still holds a value of one or more, least significant digit first:
    /// sequence `10 * component + digit`. A particle left over keeps the system's sequence, or
    /// is killed.
    SequenceFromCp {
        /// The control point whose vector spells the message.
        control_point: ControlPoint,
        /// The particles beyond what the message spells are killed.
        kill_unused: bool,
    },
    /// A class this crate does not read.
    Unsupported(String),
    /// Positions from an authored root-skinned snapshot.
    SkinnedSnapshot {
        /// Spatial placement frame.
        control_point: ControlPoint,
        /// Control point carrying the snapshot resource.
        snapshot_control_point: ControlPoint,
        /// First snapshot point.
        start: u32,
        /// Choose a point randomly rather than in emission order.
        random: bool,
        /// Copy snapshot normals as well as positions.
        set_normal: bool,
    },
    /// `C_INIT_InitSkinnedPositionFromCPSnapshot` with rigid skinning or additional parameters.
    SkinnedSnapshotWithOptions(Box<SkinnedSnapshotOptions>),
    /// `C_INIT_InitFromCPSnapshot`: initialize an attribute from a snapshot.
    InitFromCpSnapshot(Box<SnapshotAttribute>),
    /// `C_INIT_SequenceLifeTime`: derive lifetime from the sprite sequence's frame count.
    SequenceLifetime {
        /// Frames per second.
        framerate: f32,
    },
    /// `C_INIT_NormalOffset`: offset the particle normal.
    NormalOffset {
        /// Minimum and maximum offset.
        offset: [[f32; 3]; 2],
        /// Control point whose frame supplies the local axes.
        control_point: ControlPoint,
        /// The offset is in the control point's frame.
        local: bool,
        /// Normalize the output.
        normalize: bool,
    },
    /// `C_INIT_RandomNamedModelSequence`: initialize an attribute with a model sequence index.
    RandomNamedModelSequence(Box<NamedModelSequence>),
}

/// How a skinned snapshot initializer selects a point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub enum SnapshotIndexType {
    /// Advance through the snapshot, with an optional random order.
    Increment,
    /// Read the index directly from an input.
    Direct,
}

/// The full parameters of `C_INIT_InitSkinnedPositionFromCPSnapshot`.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct SkinnedSnapshotOptions {
    /// Spatial placement frame.
    pub control_point: ControlPoint,
    /// Control point carrying the snapshot resource.
    pub snapshot_control_point: ControlPoint,
    /// First snapshot point.
    pub start: u32,
    /// Choose a point at random in increment mode.
    pub random: bool,
    /// Seed for random point selection.
    pub random_seed: i32,
    /// Prepare the particle for rigid bone attachment.
    pub rigid: bool,
    /// Lock rotation with the rigid attachment (older format).
    pub rigid_rotation_lock: bool,
    /// Copy snapshot normals as well as positions.
    pub set_normal: bool,
    /// Copy snapshot radii.
    pub set_radius: bool,
    /// Copy snapshot color.
    pub copy_color: bool,
    /// Copy snapshot alpha.
    pub copy_alpha: bool,
    /// How the snapshot index is chosen.
    pub index_type: SnapshotIndexType,
    /// Particle input for direct index selection.
    pub read_index: FloatInput,
    /// Snapshot points advanced per particle.
    pub increment: f32,
    /// Extra index increment after a complete pass through the snapshot.
    pub full_loop_increment: i32,
    /// Minimum and maximum velocity along the normal.
    pub normal_velocity: [f32; 2],
    /// Apply the normal velocity without scaling by the time step.
    pub ignore_dt: bool,
    /// The share of the bone's velocity inherited.
    pub bone_velocity: f32,
    /// Maximum inherited bone velocity.
    pub max_bone_velocity: f32,
}

/// `C_INIT_InitFromCPSnapshot`'s parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct SnapshotAttribute {
    /// Control point carrying the snapshot resource, if specified.
    pub control_point: Option<ControlPoint>,
    /// Named subset of the snapshot.
    pub subset: String,
    /// The snapshot attribute, when explicitly selected.
    pub input: Option<Field>,
    /// The destination particle attribute.
    pub output: Field,
    /// A control point supplying the local frame, when enabled.
    pub local_control_point: Option<ControlPoint>,
    /// Transform angles with the local frame.
    pub local_space_angles: bool,
    /// Choose snapshot points randomly.
    pub random: bool,
    /// Seed for random point selection.
    pub random_seed: i32,
    /// Count from the last point.
    pub reverse: bool,
    /// Snapshot points advanced per particle.
    pub increment: FloatInput,
    /// Restart the index when the snapshot changes.
    pub reset_on_change: bool,
    /// An explicit particle index, negative for automatic selection.
    pub manual_index: FloatInput,
}

/// Most sequence names in one selection list.
const MAX_SEQUENCE_NAMES: usize = 64;

/// `C_INIT_RandomNamedModelSequence`'s parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct NamedModelSequence {
    /// The explicit model resource, if set.
    pub model: Option<String>,
    /// Candidate sequences, in authored order.
    pub names: Vec<String>,
    /// Use the renderer's model.
    pub model_from_renderer: bool,
    /// Shuffle the sequences.
    pub shuffle: bool,
    /// Choose the sequences in order.
    pub linear: bool,
    /// The destination particle attribute.
    pub field: Field,
}

/// `C_INIT_CreateWithinBox`' parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct WithinBox {
    /// The low corner.
    pub min: VectorInput,
    /// The high corner.
    pub max: VectorInput,
    /// The control point it is about.
    pub control_point: ControlPoint,
    /// In the control point's frame.
    pub local: bool,
    /// Spread evenly (a low-discrepancy sequence keyed by the particle's number and this seed;
    /// a negative seed is offset by the system's) rather than at random, if so.
    pub even: Option<i32>,
}

/// `C_INIT_CreateInEpitrochoid`'s parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Epitrochoid {
    /// The two axes the curve lies in, 0..2 (none: that axis stays 0).
    pub components: [Option<u8>; 2],
    /// Its centre.
    pub transform: Transform,
    /// Radians of the curve per second of creation time (or per particle).
    pub density: FloatInput,
    /// The drawing point's distance from the rolling circle's centre.
    pub offset: FloatInput,
    /// The fixed circle's radius.
    pub radius1: FloatInput,
    /// The rolling circle's radius.
    pub radius2: FloatInput,
    /// By the particle's number rather than its creation time.
    pub use_count: bool,
    /// In the transform's frame.
    pub local: bool,
    /// Added to the position rather than set.
    pub offset_existing: bool,
}

/// `C_INIT_RemapTransformToVector`'s parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct TransformToVector {
    /// The attribute.
    pub field: Field,
    /// The positions mapped, per axis.
    pub input: [[f32; 3]; 2],
    /// To these values, clamped.
    pub output: [[f32; 3]; 2],
    /// The transform read.
    pub transform: Transform,
    /// A transform whose orientation turns the output, if any.
    pub local: Option<Transform>,
    /// Only particles created within this window of the system's age, if any.
    pub window: Option<[f32; 2]>,
    /// How it is written.
    pub set_method: SetMethod,
    /// Added to the attribute (and the previous position).
    pub offset: bool,
    /// As a velocity: times the step.
    pub accelerate: bool,
    /// A bias of the output (0.5 none).
    pub bias: f32,
}

/// What a trace that does not reach the ground does (`ParticleTraceMissBehavior_t`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum TraceMiss {
    /// Nothing changes.
    Nothing,
    /// The particle dies.
    Kill,
    /// The particle goes to the trace's end.
    #[default]
    TraceEnd,
}

impl TraceMiss {
    const TABLE: [(&str, Self); 3] = [
        ("PARTICLE_TRACE_MISS_BEHAVIOR_NONE", Self::Nothing),
        ("PARTICLE_TRACE_MISS_BEHAVIOR_KILL", Self::Kill),
        ("PARTICLE_TRACE_MISS_BEHAVIOR_TRACE_END", Self::TraceEnd),
    ];

    pub(super) fn read(obj: &Obj<'_>) -> Result<Self> {
        obj.choice_of("m_nTraceMissBehavior", &Self::TABLE, 2)
    }
}

/// `C_INIT_PositionPlaceOnGround`'s parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct PlaceOnGround {
    /// How far above the ground it stays.
    pub offset: FloatInput,
    /// The longest trace.
    pub max_trace_length: FloatInput,
    /// Which way the trace goes.
    pub direction: VectorInput,
    /// What a trace that misses does.
    pub miss: TraceMiss,
    /// The attribute moved.
    pub field: Field,
    /// Only the previous position moves.
    pub previous_only: bool,
    /// The ground's normal is written.
    pub set_normal: bool,
    /// Where the normal goes.
    pub normal: Field,
    /// The radius times this is added to the offset.
    pub offset_by_radius: f32,
    /// A control point whose height above the start is kept as offset, if any.
    pub preserve_offset: Option<ControlPoint>,
}

/// `C_INIT_PositionWarp`'s parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Warp {
    /// The scale at the warp's start, per axis.
    pub min: VectorInput,
    /// At its end.
    pub max: VectorInput,
    /// The frame's control point.
    pub control_point: ControlPoint,
    /// A control point whose position scales the warp, if any.
    pub scale_control_point: Option<ControlPoint>,
    /// The warp's component that scales the radius, if any.
    pub radius_component: Option<u8>,
    /// Over how long the warp goes from its start to its end (0: a random warp between them).
    pub time: f32,
    /// When it starts.
    pub start_time: f32,
    /// The previous position's warp is times this.
    pub previous_scale: f32,
    /// From end to start.
    pub invert: bool,
    /// The particles made so far count as the time.
    pub use_count: bool,
}

/// `C_INIT_DistanceToCPInit`'s parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct DistanceToCp {
    /// The attribute.
    pub field: Field,
    /// The distances mapped.
    pub input: [FloatInput; 2],
    /// To these values.
    pub output: [FloatInput; 2],
    /// The control point.
    pub control_point: ControlPoint,
    /// How it is written.
    pub set_method: SetMethod,
    /// Only distances within the input.
    pub active_range: bool,
    /// The distance's scale per axis.
    pub distance_scale: [f32; 3],
    /// A bias of the output (0.5 none).
    pub bias: f32,
}

/// `C_INIT_SetHitboxToModel`'s parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Hitbox {
    /// The model's control point.
    pub control_point: ControlPoint,
    /// The hitbox set.
    pub set: String,
    /// One hitbox rather than any (-1 any).
    pub desired: i32,
    /// The hitboxes' scale.
    pub scale: VectorInput,
    /// A bias of the place within them.
    pub direction_bias: [f32; 3],
    /// The share of the hitbox's depth the place is within, from its surface.
    pub shell_size: FloatInput,
    /// The bones rather than the hitboxes.
    pub use_bones: bool,
}

/// `C_INIT_CreateWithinSphereTransform`'s parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Sphere {
    /// The centre.
    pub transform: Transform,
    /// The shell's inner radius.
    pub radius_min: FloatInput,
    /// Its outer radius.
    pub radius_max: FloatInput,
    /// The speed out of the centre, low end.
    pub speed_min: FloatInput,
    /// High end.
    pub speed_max: FloatInput,
    /// The exponent of the speed's draw.
    pub speed_exponent: f32,
    /// A velocity in the transform's frame, low corner.
    pub local_speed_min: VectorInput,
    /// High corner.
    pub local_speed_max: VectorInput,
    /// Scales the direction per axis.
    pub distance_bias: VectorInput,
    /// Axes the direction is made positive on.
    pub distance_bias_absolute: [bool; 3],
    /// The bias in the transform's frame.
    pub local: bool,
    /// The attribute the position goes to.
    pub output: Field,
    /// The attribute the velocity goes to (`POSITION_PREVIOUS` as a velocity).
    pub velocity: Field,
}

/// `C_INIT_RingWave`'s parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Ring {
    /// The centre.
    pub transform: Transform,
    /// Particles spaced evenly rather than at random.
    pub even: bool,
    /// Particles per turn when even (-1 the particle count).
    pub per_orbit: FloatInput,
    /// The radius.
    pub radius: FloatInput,
    /// A random offset of up to this.
    pub thickness: FloatInput,
    /// The speed out, low end.
    pub speed_min: FloatInput,
    /// High end.
    pub speed_max: FloatInput,
    /// The ring's pitch, yaw and roll in degrees.
    pub angles: [FloatInput; 3],
    /// The speed out stays level.
    pub xy_velocity_only: bool,
}

impl Initializer {
    pub(super) fn read(
        class: &str,
        obj: &Obj<'_>,
        format: u32,
        behavior_version: i32,
    ) -> Result<Self> {
        Ok(match class {
            "C_INIT_RadiusFromCPObject" => Self::RadiusFromCpObject {
                control_point: obj.control_point("m_nControlPoint", 0)?,
            },
            "C_INIT_InitFloat" => Self::InitFloat {
                field: obj.field("m_nOutputField", Field::RADIUS)?,
                value: FloatInput::read(obj, "m_InputValue", 0.0)?,
                set_method: SetMethod::read(obj)?,
                strength: FloatInput::read(obj, "m_InputStrength", 1.0)?,
            },
            "C_INIT_RandomLifeTime" => legacy_random(
                obj,
                Field::LIFE_DURATION,
                [
                    "m_fLifetimeMin",
                    "m_fLifetimeMax",
                    "m_fLifetimeRandExponent",
                ],
                0.0,
            )?,
            "C_INIT_RandomRadius" => legacy_random(
                obj,
                Field::RADIUS,
                ["m_flRadiusMin", "m_flRadiusMax", "m_flRadiusRandExponent"],
                1.0,
            )?,
            "C_INIT_RandomRotation" => legacy_rotation(obj, Field::ROLL)?,
            "C_INIT_RandomRotationSpeed" => legacy_rotation(obj, Field::ROLL_SPEED)?,
            "C_INIT_RandomYaw" => legacy_rotation(obj, Field::YAW)?,
            "C_INIT_RandomAlpha" => legacy_alpha(obj)?,
            "C_INIT_RandomScalar" => {
                let field = obj.field("m_nFieldOutput", Field::RADIUS)?;
                legacy_random(obj, field, ["m_flMin", "m_flMax", "m_flExponent"], 0.0)?
            }
            "C_INIT_RandomColor" => Self::RandomColor {
                min: obj.color("m_ColorMin", [1.0; 3])?,
                max: obj.color("m_ColorMax", [1.0; 3])?,
                field: obj.field("m_nFieldOutput", Field::COLOR)?,
            },
            "C_INIT_RandomSequence" if !obj.has("m_WeightedList") => Self::RandomSequence {
                min: obj.int_in("m_nSequenceMin", 0, 0, 1 << 16)? as i32,
                max: obj.int_in("m_nSequenceMax", 0, 0, 1 << 16)? as i32,
                shuffle: obj.bool("m_bShuffle", false)?,
                linear: obj.bool("m_bLinear", false)?,
            },
            "C_INIT_RandomYawFlip" => Self::RandomYawFlip {
                percent: obj.float("m_flPercent", 0.5)?,
            },
            "C_INIT_RandomVectorComponent" => Self::RandomVectorComponent {
                field: obj.field("m_nFieldOutput", Field::POSITION)?,
                component: u8::try_from(obj.int_clamped("m_nComponent", 0, 0, 2)?)
                    .unwrap_or_default(),
                min: obj.float("m_flMin", 0.0)?,
                max: obj.float("m_flMax", 1.0)?,
            },
            "C_INIT_CreateWithinSphere" | "C_INIT_CreateWithinSphereTransform" => {
                Self::CreateWithinSphere(Box::new(sphere(obj, format)?))
            }
            "C_INIT_PositionOffset" => Self::PositionOffset {
                min: VectorInput::read(obj, "m_OffsetMin", [0.0; 3])?,
                max: VectorInput::read(obj, "m_OffsetMax", [0.0; 3])?,
                transform: Transform::read(obj, "m_nControlPointNumber", true)?,
                local: obj.bool("m_bLocalCoords", false)?,
                proportional: obj.bool("m_bProportional", false)?,
            },
            "C_INIT_InitialVelocityNoise" => velocity_noise(obj)?,
            "C_INIT_VelocityRandom" => Self::VelocityRandom {
                local_min: VectorInput::read(obj, "m_LocalCoordinateSystemSpeedMin", [0.0; 3])?,
                local_max: VectorInput::read(obj, "m_LocalCoordinateSystemSpeedMax", [0.0; 3])?,
                speed_min: FloatInput::read(obj, "m_fSpeedMin", 0.0)?,
                speed_max: FloatInput::read(obj, "m_fSpeedMax", 0.0)?,
                control_point: obj.control_point("m_nControlPointNumber", 0)?,
                ignore_dt: obj.bool("m_bIgnoreDT", false)?,
            },
            "C_INIT_RingWave" => Self::RingWave(Box::new(ring(obj)?)),
            "C_INIT_RemapParticleCountToScalar" if !obj.has("m_nScaleControlPoint") => {
                count_to_scalar(obj)?
            }
            "C_INIT_AgeNoise" => age_noise(obj)?,
            "C_INIT_InheritVelocity" => Self::InheritVelocity {
                control_point: obj.control_point("m_nControlPointNumber", 0)?,
                scale: obj.float("m_flVelocityScale", 1.0)?,
            },
            "C_INIT_InitVec" => Self::InitVec {
                field: obj.field("m_nOutputField", Field::COLOR)?,
                value: VectorInput::read(obj, "m_InputValue", [0.0; 3])?,
                set_method: SetMethod::read(obj)?,
                normalized: obj.bool("m_bNormalizedOutput", false)?,
                write_previous: obj.bool("m_bWritePreviousPosition", false)?,
            },
            "C_INIT_PositionPlaceOnGround" => Self::PositionPlaceOnGround(Box::new(ground(obj)?)),
            "C_INIT_PositionWarp" => Self::PositionWarp(Box::new(warp(obj)?)),
            "C_INIT_VelocityFromCP" => velocity_from_cp(obj)?,
            "C_INIT_DistanceToCPInit" if !obj.bool("m_bLOS", false)? => {
                Self::DistanceToCp(Box::new(distance_to_cp(obj)?))
            }
            "C_INIT_Orient2DRelToCP" => Self::Orient2dRelToCp {
                control_point: obj.control_point("m_nCP", 0)?,
                field: obj.field("m_nFieldOutput", Field::ROLL)?,
                offset_degrees: obj.float("m_flRotOffset", 0.0)?,
            },
            "C_INIT_CreateFromParentParticles" => Self::CreateFromParentParticles {
                velocity_scale: obj.float("m_flVelocityScale", 0.0)?,
                increment: obj.float("m_flIncrement", 1.0)?.clamp(-1e4, 1e4),
                random: obj.bool("m_bRandomDistribution", false)?,
                random_seed: obj.int32("m_nRandomSeed", 0)?,
                sub_frame: obj.bool("m_bSubFrame", true)?,
            },
            "C_INIT_SetHitboxToModel" => Self::SetHitboxToModel(Box::new(hitbox(obj)?)),
            "C_INIT_CreateSequentialPath" | "C_INIT_CreateSequentialPathV2" => {
                Self::CreateSequentialPath(Box::new(SequentialPath::read(obj)?))
            }
            "C_INIT_CreateWithinBox" => Self::CreateWithinBox(Box::new(within_box(obj)?)),
            "C_INIT_CreateInEpitrochoid" => Self::CreateInEpitrochoid(Box::new(epitrochoid(obj)?)),
            "C_INIT_CreationNoise" => Self::CreationNoise(Box::new(CreationNoise::read(obj)?)),
            "C_INIT_RandomSecondSequence" => Self::RandomSecondSequence {
                min: obj.int_in("m_nSequenceMin", 0, 0, 1 << 16)? as i32,
                max: obj.int_in("m_nSequenceMax", 0, 0, 1 << 16)? as i32,
            },
            "C_INIT_RemapTransformToVector" | "C_INIT_RemapCPtoVector" => {
                Self::RemapTransformToVector(Box::new(transform_to_vector(obj)?))
            }
            // Before `vpcf57` the transform was the control point `m_nControlPointNumber`.
            "C_INIT_NormalAlignToCP" => Self::NormalAlignToCp {
                transform: Transform::read_member(
                    obj,
                    "m_transformInput",
                    "m_nControlPointNumber",
                    true,
                )?,
                axis: obj.choice("m_nControlPointAxis", &AXES, 0)? as u8,
            },
            "C_INIT_InheritFromParentParticles" => Self::InheritFromParentParticles {
                scale: obj.float("m_flScale", 1.0)?,
                field: obj.field("m_nFieldOutput", Field::RADIUS)?,
                increment: obj.int_in("m_nIncrement", 1, -(1 << 16), 1 << 16)? as i32,
                random: obj.bool("m_bRandomDistribution", false)?,
                random_seed: obj.int32("m_nRandomSeed", 0)?,
                write_parent: behavior_version >= 9,
            },
            // Before `vpcf47` the transform was the control point `m_nCP`.
            "C_INIT_RemapInitialDirectionToTransformToVector"
            | "C_INIT_RemapInitialDirectionToCPToVector" => {
                Self::RemapInitialDirectionToTransformToVector {
                    transform: Transform::read(obj, "m_nCP", true)?,
                    field: obj.field("m_nFieldOutput", Field::POSITION)?,
                    scale: obj.float("m_flScale", 1.0)?,
                    offset_rotation_degrees: obj.float("m_flOffsetRot", 0.0)?,
                    offset_axis: obj.vec3("m_vecOffsetAxis", [0.0; 3])?,
                    normalize: obj.bool("m_bNormalize", false)?,
                }
            }
            "C_INIT_CreateOnModel" => match OnModel::read(obj)? {
                Some(on_model) => Self::CreateOnModel(Box::new(on_model)),
                None => Self::Unsupported(class.to_owned()),
            },
            "C_INIT_InitSkinnedPositionFromCPSnapshot" => skinned_snapshot(obj)?,
            "C_INIT_InitFromCPSnapshot" => {
                Self::InitFromCpSnapshot(Box::new(snapshot_attribute(obj)?))
            }
            "C_INIT_SequenceLifeTime" => Self::SequenceLifetime {
                framerate: obj.float("m_flFramerate", 30.0)?,
            },
            "C_INIT_NormalOffset" => Self::NormalOffset {
                offset: [
                    obj.vec3("m_OffsetMin", [0.0; 3])?,
                    obj.vec3("m_OffsetMax", [0.0; 3])?,
                ],
                control_point: obj.control_point("m_nControlPointNumber", 0)?,
                local: obj.bool("m_bLocalCoords", false)?,
                normalize: obj.bool("m_bNormalize", false)?,
            },
            "C_INIT_RandomNamedModelSequence" => {
                Self::RandomNamedModelSequence(Box::new(named_model_sequence(obj)?))
            }
            "C_INIT_StatusEffect" => Self::StatusEffect(Box::new(status_effect(obj)?)),
            // The game can also lay the batch out in a row; no stock system asks it to.
            "C_INIT_SequenceFromCP" if obj.vec3("m_vecOffset", [0.0; 3])? == [0.0; 3] => {
                Self::SequenceFromCp {
                    control_point: obj.control_point("m_nCP", 1)?,
                    kill_unused: obj.bool("m_bKillUnused", false)?,
                }
            }
            other => Self::Unsupported(other.to_owned()),
        })
    }

    pub(super) fn validate(&self) -> Result<()> {
        match self {
            Self::SkinnedSnapshotWithOptions(snapshot)
                if snapshot.start > super::MAX_SNAPSHOT_POINTS as u32 =>
            {
                Err(malformed(WHAT, "snapshot start exceeds point limit"))
            }
            Self::InitFromCpSnapshot(snapshot) if snapshot.subset.len() > MAX_NAME => {
                Err(malformed(WHAT, "a snapshot subset name is too long"))
            }
            Self::RandomNamedModelSequence(sequence) => sequence.validate(),
            Self::StatusEffect(status) => status.validate(),
            _ => Ok(()),
        }
    }
}

const SKINNED_SNAPSHOT_EXTRA_MEMBERS: &[&str] = &[
    "m_nRandomSeed",
    "m_bSetRadius",
    "m_bCopyColor",
    "m_bCopyAlpha",
    "m_nIndexType",
    "m_flReadIndex",
    "m_flIncrement",
    "m_nFullLoopIncrement",
    "m_flMinNormalVelocity",
    "m_flMaxNormalVelocity",
    "m_bIgnoreDt",
    "m_flBoneVelocity",
    "m_flBoneVelocityMax",
];

fn skinned_snapshot(obj: &Obj<'_>) -> Result<Initializer> {
    let control_point = obj.control_point("m_nControlPointNumber", 0)?;
    let snapshot_control_point = obj.control_point("m_nSnapshotControlPointNumber", 1)?;
    let start = obj.int_in(
        "m_nSnapShotStartPoint",
        0,
        0,
        super::MAX_SNAPSHOT_POINTS as i64,
    )? as u32;
    let random = obj.bool("m_bRandom", false)?;
    let set_normal = obj.bool("m_bSetNormal", false)?;
    let rigid = obj.bool("m_bRigid", false)?;
    let rigid_rotation_lock = obj.bool("m_bRigidRotationLock", false)?;
    // Keep the original variant when its fields describe the whole initializer.
    if !rigid
        && !rigid_rotation_lock
        && !SKINNED_SNAPSHOT_EXTRA_MEMBERS
            .iter()
            .any(|key| obj.has(key))
    {
        return Ok(Initializer::SkinnedSnapshot {
            control_point,
            snapshot_control_point,
            start,
            random,
            set_normal,
        });
    }
    const INDEX_TYPES: [(&str, SnapshotIndexType); 2] = [
        ("SNAPSHOT_INDEX_INCREMENT", SnapshotIndexType::Increment),
        ("SNAPSHOT_INDEX_DIRECT", SnapshotIndexType::Direct),
    ];
    let index_type = obj.choice_of("m_nIndexType", &INDEX_TYPES, 0)?;
    Ok(Initializer::SkinnedSnapshotWithOptions(Box::new(
        SkinnedSnapshotOptions {
            control_point,
            snapshot_control_point,
            start,
            random,
            random_seed: obj.int32("m_nRandomSeed", 0)?,
            rigid,
            rigid_rotation_lock,
            set_normal,
            set_radius: obj.bool("m_bSetRadius", false)?,
            copy_color: obj.bool("m_bCopyColor", false)?,
            copy_alpha: obj.bool("m_bCopyAlpha", false)?,
            index_type,
            read_index: FloatInput::read(obj, "m_flReadIndex", 0.0)?,
            increment: obj.float("m_flIncrement", 1.0)?,
            full_loop_increment: obj.int32("m_nFullLoopIncrement", 0)?,
            normal_velocity: obj.float_pair(
                "m_flMinNormalVelocity",
                0.0,
                "m_flMaxNormalVelocity",
                0.0,
            )?,
            ignore_dt: obj.bool("m_bIgnoreDt", false)?,
            bone_velocity: obj.float("m_flBoneVelocity", 0.0)?,
            max_bone_velocity: obj.float("m_flBoneVelocityMax", 0.0)?,
        },
    )))
}

// Legacy VPCF scalar initializers compile to InitFloat from VPCF 39 on.
fn legacy_random(
    obj: &Obj<'_>,
    field: Field,
    [lo, hi, exponent]: [&str; 3],
    default: f32,
) -> Result<Initializer> {
    let min = obj.float(lo, default)?;
    let max = obj.float(hi, default)?;
    legacy_init_float(obj, field, min, max, exponent, false)
}

fn legacy_rotation(obj: &Obj<'_>, default_field: Field) -> Result<Initializer> {
    let field = obj.field("m_nFieldOutput", default_field)?;
    let base = obj.float("m_flDegrees", 0.0)?;
    let min = base + obj.float("m_flDegreesMin", 0.0)?;
    let max = base + obj.float("m_flDegreesMax", 360.0)?;
    if !min.is_finite() || !max.is_finite() {
        return Err(malformed(WHAT, "rotation range is not finite"));
    }
    let sign_flip = obj.bool("m_bRandomlyFlipDirection", true)?;
    legacy_init_float(obj, field, min, max, "m_flRotationRandExponent", sign_flip)
}

fn legacy_alpha(obj: &Obj<'_>) -> Result<Initializer> {
    let field = obj.field("m_nFieldOutput", Field::ALPHA)?;
    let min = obj.float("m_nAlphaMin", 255.0)?.clamp(0.0, 255.0) / 255.0;
    let max = obj.float("m_nAlphaMax", 255.0)?.clamp(0.0, 255.0) / 255.0;
    legacy_init_float(obj, field, min, max, "m_flAlphaRandExponent", false)
}

fn legacy_init_float(
    obj: &Obj<'_>,
    field: Field,
    min: f32,
    max: f32,
    exponent: &str,
    sign_flip: bool,
) -> Result<Initializer> {
    let value = if min == max && !sign_flip && !obj.has(exponent) {
        FloatInput::Literal(min)
    } else {
        let bias = if obj.has(exponent) {
            let e = obj.float(exponent, 1.0)?;
            let parameter = if e >= 1.0 {
                -((e - 1.0) / 19.0).min(1.0)
            } else {
                1.0 - e.max(0.0)
            };
            Some(Bias {
                kind: BiasKind::Exponential,
                parameter,
            })
        } else {
            None
        };
        FloatInput::Random {
            min,
            max,
            bias,
            varying: false,
            sign_flip,
        }
    };
    Ok(Initializer::InitFloat {
        field,
        value,
        set_method: SetMethod::Replace,
        strength: FloatInput::Literal(1.0),
    })
}

fn snapshot_attribute(obj: &Obj<'_>) -> Result<SnapshotAttribute> {
    let key = "m_nAttributeToRead";
    let input = match obj.get(key) {
        None => None,
        Some(value) => {
            // Alyx authored the field number as a decimal string.
            let id = value
                .as_i64()
                .or_else(|| value.as_str()?.parse().ok())
                .ok_or_else(|| malformed(WHAT, "invalid snapshot input field"))?;
            if id == -1 {
                None
            } else {
                Some(
                    Field::from_id(id)
                        .ok_or_else(|| malformed(WHAT, "unknown snapshot input field"))?,
                )
            }
        }
    };
    let subset = obj.str("m_strSnapshotSubset")?.unwrap_or_default();
    if subset.len() > MAX_NAME {
        return Err(malformed(WHAT, "a snapshot subset name is too long"));
    }
    Ok(SnapshotAttribute {
        control_point: obj.optional_control_point("m_nControlPointNumber", 0)?,
        subset: subset.to_owned(),
        input,
        output: obj.field("m_nAttributeToWrite", Field::POSITION)?,
        local_control_point: obj.optional_control_point("m_nLocalSpaceCP", 0)?,
        local_space_angles: obj.bool("m_bLocalSpaceAngles", false)?,
        random: obj.bool("m_bRandom", false)?,
        random_seed: obj.int32("m_nRandomSeed", 0)?,
        reverse: obj.bool("m_bReverse", false)?,
        increment: FloatInput::read(obj, "m_nSnapShotIncrement", 1.0)?,
        reset_on_change: obj.bool("m_bResetSnapshotIndexOnChanges", false)?,
        manual_index: FloatInput::read(obj, "m_nManualSnapshotIndex", -1.0)?,
    })
}

fn named_model_sequence(obj: &Obj<'_>) -> Result<NamedModelSequence> {
    let model = obj.str("m_hModel")?.filter(|path| !path.is_empty());
    let names = obj
        .array("m_names", MAX_SEQUENCE_NAMES)?
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| malformed(WHAT, "m_names contains a non-string sequence name"))
        })
        .collect::<Result<Vec<_>>>()?;
    let sequence = NamedModelSequence {
        model: model.map(str::to_owned),
        names,
        model_from_renderer: obj.bool("m_bModelFromRenderer", false)?,
        shuffle: obj.bool("m_bShuffle", false)?,
        linear: obj.bool("m_bLinear", false)?,
        field: obj.field("m_nFieldOutput", Field::POSITION)?,
    };
    sequence.validate()?;
    Ok(sequence)
}

impl NamedModelSequence {
    fn validate(&self) -> Result<()> {
        if self
            .model
            .as_ref()
            .is_some_and(|path| path.len() > MAX_NAME)
        {
            return Err(malformed(WHAT, "a sequence model's path is too long"));
        }
        if self.names.len() > MAX_SEQUENCE_NAMES
            || self.names.iter().any(|name| name.len() > MAX_NAME)
        {
            return Err(malformed(
                WHAT,
                "too many model sequences or a sequence name is too long",
            ));
        }
        Ok(())
    }
}

/// A control point's axes, in `ParticleControlPointAxis_t` order.
const AXES: [&str; 6] = [
    "PARTICLE_CP_AXIS_X",
    "PARTICLE_CP_AXIS_Y",
    "PARTICLE_CP_AXIS_Z",
    "PARTICLE_CP_AXIS_NEGATIVE_X",
    "PARTICLE_CP_AXIS_NEGATIVE_Y",
    "PARTICLE_CP_AXIS_NEGATIVE_Z",
];

fn within_box(obj: &Obj<'_>) -> Result<WithinBox> {
    let even = match obj.object("m_randomnessParameters")? {
        Some(r) if r.bool("m_bDistributeEvenly", false)? => Some(r.int32("m_nSeed", 0)?),
        _ => None,
    };
    Ok(WithinBox {
        min: VectorInput::read(obj, "m_vecMin", [0.0; 3])?,
        max: VectorInput::read(obj, "m_vecMax", [0.0; 3])?,
        control_point: obj.control_point("m_nControlPointNumber", 0)?,
        local: obj.bool("m_bLocalSpace", false)?,
        even,
    })
}

fn epitrochoid(obj: &Obj<'_>) -> Result<Epitrochoid> {
    let component = |key: &str, default: i64| -> Result<Option<u8>> {
        Ok(u8::try_from(obj.int_clamped(key, default, -1, 2)?).ok())
    };
    Ok(Epitrochoid {
        components: [
            component("m_nComponent1", 0)?,
            component("m_nComponent2", 1)?,
        ],
        // Before `vpcf55` the centre was the control point `m_nControlPointNumber`.
        transform: Transform::read(obj, "m_nControlPointNumber", true)?,
        density: FloatInput::read(obj, "m_flParticleDensity", 10.0)?,
        offset: FloatInput::read(obj, "m_flOffset", 4.0)?,
        radius1: FloatInput::read(obj, "m_flRadius1", 40.0)?,
        radius2: FloatInput::read(obj, "m_flRadius2", 24.0)?,
        use_count: obj.bool("m_bUseCount", false)?,
        local: obj.bool("m_bUseLocalCoords", false)?,
        offset_existing: obj.bool("m_bOffsetExistingPos", false)?,
    })
}

pub(super) fn transform_to_vector(obj: &Obj<'_>) -> Result<TransformToVector> {
    // Before `vpcf46` the transform was the control point `m_nCPInput`, and a local frame the
    // control point `m_nLocalSpaceCP` when set.
    let local = if obj.has("m_LocalSpaceTransform") {
        match Transform::read_member(obj, "m_LocalSpaceTransform", "", true)? {
            Transform::Identity => None,
            transform => Some(transform),
        }
    } else {
        obj.optional_control_point("m_nLocalSpaceCP", -1)?
            .map(Transform::point)
    };
    let [start, end] = obj.float_pair("m_flStartTime", -1.0, "m_flEndTime", -1.0)?;
    Ok(TransformToVector {
        field: obj.field("m_nFieldOutput", Field::POSITION)?,
        input: [
            obj.vec3("m_vInputMin", [0.0; 3])?,
            obj.vec3("m_vInputMax", [0.0; 3])?,
        ],
        output: [
            obj.vec3("m_vOutputMin", [0.0; 3])?,
            obj.vec3("m_vOutputMax", [0.0; 3])?,
        ],
        transform: Transform::read(obj, "m_nCPInput", true)?,
        local,
        window: (start != -1.0 && end != -1.0).then_some([start, end]),
        set_method: SetMethod::read(obj)?,
        offset: obj.bool("m_bOffset", false)?,
        accelerate: obj.bool("m_bAccelerate", false)?,
        bias: obj.float("m_flRemapBias", 0.5)?,
    })
}

fn ground(obj: &Obj<'_>) -> Result<PlaceOnGround> {
    let set_normal = obj.bool("m_bSetNormal", false)?;
    let mut normal = obj.field("m_nGroundNormalAttribute", Field::NORMAL)?;
    let mut direction = VectorInput::read(obj, "m_vecTraceDir", [0.0, 0.0, -1.0])?;
    // Before `vpcf64` a trace along an attribute was a flag and that attribute.
    if obj.bool("m_bTraceAlongNormal", false)? {
        let along = obj.field("m_nTraceDirectionAttribute", Field::NORMAL)?;
        if set_normal {
            normal = along;
        }
        direction = VectorInput::ParticleVector {
            field: along,
            initial: false,
            scale: [1.0; 3],
        };
    }
    let preserve_offset = obj.optional_control_point("m_nPreserveOffsetCP", -1)?;
    Ok(PlaceOnGround {
        offset: FloatInput::read(obj, "m_flOffset", 0.0)?,
        max_trace_length: FloatInput::read(obj, "m_flMaxTraceLength", 128.0)?,
        direction,
        miss: TraceMiss::read(obj)?,
        field: obj.field("m_nAttribute", Field::POSITION)?,
        previous_only: obj.bool("m_bSetPXYZOnly", false)?,
        set_normal,
        normal,
        offset_by_radius: obj.float("m_flOffsetByRadiusFactor", 0.0)?,
        preserve_offset,
    })
}

fn warp(obj: &Obj<'_>) -> Result<Warp> {
    let scale_control_point = obj.optional_control_point("m_nScaleControlPointNumber", -1)?;
    let radius = obj.int_clamped("m_nRadiusComponent", -1, -1, 2)?;
    Ok(Warp {
        min: VectorInput::read(obj, "m_vecWarpMin", [1.0; 3])?,
        max: VectorInput::read(obj, "m_vecWarpMax", [1.0; 3])?,
        control_point: obj.control_point("m_nControlPointNumber", 0)?,
        scale_control_point,
        radius_component: u8::try_from(radius).ok(),
        time: obj.float("m_flWarpTime", 0.0)?,
        start_time: obj.float("m_flWarpStartTime", 0.0)?,
        previous_scale: obj.float("m_flPrevPosScale", 1.0)?,
        invert: obj.bool("m_bInvertWarp", false)?,
        use_count: obj.bool("m_bUseCount", false)?,
    })
}

fn velocity_from_cp(obj: &Obj<'_>) -> Result<Initializer> {
    // Before `vpcf57` the velocity was a control point's value, or its difference from a
    // second one, in the frame of a third.
    let (velocity, transform) = if obj.has("m_velocityInput") {
        let transform = if obj.has("m_transformInput") {
            Transform::read_member(obj, "m_transformInput", "m_nControlPointLocal", true)?
        } else {
            Transform::Identity
        };
        (
            VectorInput::read(obj, "m_velocityInput", [0.0; 3])?,
            transform,
        )
    } else {
        let point = |key: &str, default: i64| -> Result<Option<ControlPoint>> {
            let index = obj.int(key, default)?;
            Ok(u8::try_from(index).ok().and_then(ControlPoint::new))
        };
        let velocity = match (
            point("m_nControlPoint", 0)?,
            point("m_nControlPointCompare", -1)?,
        ) {
            (Some(control_point), None) => VectorInput::ControlPointValue {
                control_point,
                scale: [1.0; 3],
            },
            (Some(control_point), Some(delta)) => VectorInput::ControlPointDelta {
                control_point,
                delta,
            },
            (None, _) => VectorInput::Literal([0.0; 3]),
        };
        let transform =
            point("m_nControlPointLocal", -1)?.map_or(Transform::Identity, Transform::point);
        (velocity, transform)
    };
    Ok(Initializer::VelocityFromCp {
        velocity,
        transform,
        scale: obj.float("m_flVelocityScale", 1.0)?,
        direction_only: obj.bool("m_bDirectionOnly", false)?,
    })
}

fn distance_to_cp(obj: &Obj<'_>) -> Result<DistanceToCp> {
    Ok(DistanceToCp {
        field: obj.field("m_nFieldOutput", Field::RADIUS)?,
        input: [
            FloatInput::read(obj, "m_flInputMin", 0.0)?,
            FloatInput::read(obj, "m_flInputMax", 128.0)?,
        ],
        output: [
            FloatInput::read(obj, "m_flOutputMin", 0.0)?,
            FloatInput::read(obj, "m_flOutputMax", 1.0)?,
        ],
        control_point: obj.control_point("m_nStartCP", 0)?,
        set_method: SetMethod::read(obj)?,
        active_range: obj.bool("m_bActiveRange", false)?,
        distance_scale: obj.vec3("m_vecDistanceScale", [1.0; 3])?,
        bias: obj.float("m_flRemapBias", 0.5)?,
    })
}

fn hitbox(obj: &Obj<'_>) -> Result<Hitbox> {
    let set = set_name(obj)?;
    Ok(Hitbox {
        control_point: obj.control_point("m_nControlPointNumber", 0)?,
        set: set.to_owned(),
        desired: obj.int_in("m_nDesiredHitbox", -1, -1, 1 << 16)? as i32,
        scale: VectorInput::read(obj, "m_vecHitBoxScale", [1.0; 3])?,
        direction_bias: obj.vec3("m_vecDirectionBias", [0.0; 3])?,
        shell_size: FloatInput::read(obj, "m_flShellSize", 1.0)?,
        use_bones: obj.bool("m_bUseBones", false)?,
    })
}

fn sphere(obj: &Obj<'_>, format: u32) -> Result<Sphere> {
    let mut transform = Transform::read(obj, "m_nControlPointNumber", true)?;
    // Before `vpcf50` a range of control points was spelled out beside the first one.
    if let (Transform::ControlPoint { range_max, .. }, false) =
        (&mut transform, obj.has("m_TransformInput"))
    {
        let highest = obj.bool("m_bUseHighestEndCP", false)?;
        if highest || obj.bool("m_bDistributeInCPRange", false)? {
            let max = obj.int_in(
                "m_nControlPointNumberMax",
                0,
                -1,
                i64::from(MAX_CONTROL_POINT),
            )?;
            *range_max = ControlPoint::new(if highest {
                MAX_CONTROL_POINT
            } else {
                max.max(0) as u8
            });
        }
    }
    let mut local_speed_min = VectorInput::read(obj, "m_LocalCoordinateSystemSpeedMin", [0.0; 3])?;
    let mut local_speed_max = VectorInput::read(obj, "m_LocalCoordinateSystemSpeedMax", [0.0; 3])?;
    if format < LOCAL_SPEED_FLIP {
        local_speed_min = local_speed_min.negated_y();
        local_speed_max = local_speed_max.negated_y();
    }
    let absolute = obj.vec3("m_vecDistanceBiasAbs", [0.0; 3])?;
    Ok(Sphere {
        transform,
        radius_min: FloatInput::read(obj, "m_fRadiusMin", 0.0)?,
        radius_max: FloatInput::read(obj, "m_fRadiusMax", 0.0)?,
        speed_min: FloatInput::read(obj, "m_fSpeedMin", 0.0)?,
        speed_max: FloatInput::read(obj, "m_fSpeedMax", 0.0)?,
        speed_exponent: obj.float("m_fSpeedRandExp", 1.0)?.clamp(-255.0, 255.0),
        local_speed_min,
        local_speed_max,
        distance_bias: VectorInput::read(obj, "m_vecDistanceBias", [1.0; 3])?,
        distance_bias_absolute: absolute.map(|a| a != 0.0),
        local: obj.bool("m_bLocalCoords", false)?,
        output: obj.field("m_nFieldOutput", Field::POSITION)?,
        velocity: obj.field("m_nFieldVelocity", Field::POSITION_PREVIOUS)?,
    })
}

fn velocity_noise(obj: &Obj<'_>) -> Result<Initializer> {
    // Before `vpcf53` the frame was a control point's only when `m_bLocalSpace` said so.
    let transform = if obj.has("m_TransformInput") || obj.bool("m_bLocalSpace", false)? {
        Transform::read(obj, "m_nControlPointNumber", true)?
    } else {
        Transform::Identity
    };
    let flags = |key: &str| -> Result<[bool; 3]> { Ok(obj.vec3(key, [0.0; 3])?.map(|v| v != 0.0)) };
    Ok(Initializer::InitialVelocityNoise {
        min: VectorInput::read(obj, "m_vecOutputMin", [0.0; 3])?,
        max: VectorInput::read(obj, "m_vecOutputMax", [1.0; 3])?,
        scale: FloatInput::read(obj, "m_flNoiseScale", 1.0)?,
        scale_location: FloatInput::read(obj, "m_flNoiseScaleLoc", 0.01)?,
        offset: FloatInput::read(obj, "m_flOffset", 0.0)?,
        offset_location: VectorInput::read(obj, "m_vecOffsetLoc", [0.0; 3])?,
        absolute: flags("m_vecAbsVal")?,
        absolute_inverted: flags("m_vecAbsValInv")?,
        transform,
        ignore_dt: obj.bool("m_bIgnoreDt", false)?,
    })
}

fn ring(obj: &Obj<'_>) -> Result<Ring> {
    Ok(Ring {
        transform: Transform::read(obj, "m_nControlPointNumber", true)?,
        even: obj.bool("m_bEvenDistribution", false)?,
        per_orbit: FloatInput::read(obj, "m_flParticlesPerOrbit", -1.0)?,
        radius: FloatInput::read(obj, "m_flInitialRadius", 0.0)?,
        thickness: FloatInput::read(obj, "m_flThickness", 0.0)?,
        speed_min: FloatInput::read(obj, "m_flInitialSpeedMin", 0.0)?,
        speed_max: FloatInput::read(obj, "m_flInitialSpeedMax", 0.0)?,
        angles: [
            FloatInput::read(obj, "m_flPitch", 0.0)?,
            FloatInput::read(obj, "m_flYaw", 0.0)?,
            FloatInput::read(obj, "m_flRoll", 0.0)?,
        ],
        xy_velocity_only: obj.bool("m_bXYVelocityOnly", true)?,
    })
}

fn count_to_scalar(obj: &Obj<'_>) -> Result<Initializer> {
    Ok(Initializer::RemapParticleCountToScalar {
        field: obj.field("m_nFieldOutput", Field::RADIUS)?,
        input: [obj.int("m_nInputMin", 0)?, obj.int("m_nInputMax", 10)?],
        output: obj.float_pair("m_flOutputMin", 0.0, "m_flOutputMax", 1.0)?,
        active_range: obj.bool("m_bActiveRange", false)?,
        invert: obj.bool("m_bInvert", false)?,
        wrap: obj.bool("m_bWrap", false)?,
        bias: obj.float("m_flRemapBias", 0.5)?,
        set_method: SetMethod::read(obj)?,
    })
}

fn age_noise(obj: &Obj<'_>) -> Result<Initializer> {
    Ok(Initializer::AgeNoise {
        absolute: obj.bool("m_bAbsVal", false)?,
        absolute_inverted: obj.bool("m_bAbsValInv", false)?,
        offset: obj.float("m_flOffset", 0.0)?,
        age_min: obj.float("m_flAgeMin", 0.0)?,
        age_max: obj.float("m_flAgeMax", 1.0)?,
        scale: obj.float("m_flNoiseScale", 1.0)?,
        scale_location: obj.float("m_flNoiseScaleLoc", 1.0)?,
        offset_location: obj.vec3("m_vecOffsetLoc", [0.0; 3])?,
    })
}

/// How `C_INIT_StatusEffect`'s detail-2 texture blends onto the hero (`Detail2Combo_t`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub enum Detail2Combo {
    /// Detail-2 blending is disabled.
    #[default]
    Off,
    /// Additive detail-2 overlay.
    Add,
    /// Additive self-illuminated detail-2 overlay.
    AddSelfIllum,
    /// Modulate-2x detail-2 overlay.
    Mod2x,
    /// Multiplicative detail-2 overlay.
    Mul,
    /// Crossfade detail-2 overlay.
    Crossfade,
}

const DETAIL2_COMBOS: [(&str, Detail2Combo); 7] = [
    ("DETAIL_2_COMBO_UNINITIALIZED", Detail2Combo::Off),
    ("DETAIL_2_COMBO_OFF", Detail2Combo::Off),
    ("DETAIL_2_COMBO_ADD", Detail2Combo::Add),
    ("DETAIL_2_COMBO_ADD_SELF_ILLUM", Detail2Combo::AddSelfIllum),
    ("DETAIL_2_COMBO_MOD2X", Detail2Combo::Mod2x),
    ("DETAIL_2_COMBO_MUL", Detail2Combo::Mul),
    ("DETAIL_2_COMBO_CROSSFADE", Detail2Combo::Crossfade),
];

/// `C_INIT_StatusEffect`'s hero-material tint parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct StatusEffectInit {
    /// Blend weight of `m_pTextureColorWarp` (0..1).
    pub color_warp_intensity: f32,
    /// Blend mode for `m_pTextureDetail2`.
    pub detail2_combo: Detail2Combo,
    /// Blend factor for `m_pTextureDetail2`.
    pub detail2_blend_factor: f32,
    /// UV tiling scale for `m_pTextureDetail2`.
    pub detail2_scale: f32,
    /// Rim-light sRGB colour (0..1) when authored.
    pub rim_light_color: Option<[f32; 3]>,
    /// Rim-light intensity scale.
    pub rim_light_scale: f32,
    /// Specular sRGB colour (0..1) when authored.
    pub specular_color: Option<[f32; 3]>,
    /// Specular intensity scale.
    pub specular_scale: f32,
    /// Specular exponent override.
    pub specular_exponent: f32,
    /// Blend factor pushing specular mask toward full (0..1).
    pub specular_blend_to_full: f32,
    /// Blend factor pushing specular exponent mask toward full (0..1).
    pub specular_exponent_blend_to_full: f32,
    /// Blend factor pushing metalness mask toward full (0..1).
    pub metalness_blend_to_full: f32,
    /// Blend factor pushing self-illumination toward full (0..1).
    pub self_illum_blend_to_full: f32,
    /// Blend factor pushing diffuse warp toward full (0..1).
    pub diffuse_warp_blend_to_full: f32,
    /// Ambient light multiplier.
    pub ambient_scale: f32,
    /// Environment map reflection intensity.
    pub env_map_intensity: f32,
}

impl StatusEffectInit {
    fn validate(&self) -> Result<()> {
        let scalars = [
            self.color_warp_intensity,
            self.detail2_blend_factor,
            self.detail2_scale,
            self.rim_light_scale,
            self.specular_scale,
            self.specular_exponent,
            self.specular_blend_to_full,
            self.specular_exponent_blend_to_full,
            self.metalness_blend_to_full,
            self.self_illum_blend_to_full,
            self.diffuse_warp_blend_to_full,
            self.ambient_scale,
            self.env_map_intensity,
        ];
        if !scalars.iter().all(|v| v.is_finite())
            || self
                .rim_light_color
                .is_some_and(|c| !c.iter().all(|v| v.is_finite()))
            || self
                .specular_color
                .is_some_and(|c| !c.iter().all(|v| v.is_finite()))
        {
            return Err(malformed(WHAT, "a status effect value that is no number"));
        }
        Ok(())
    }
}

fn status_effect(obj: &Obj<'_>) -> Result<StatusEffectInit> {
    let rim_light_color = if obj.has("m_rimLightColor") {
        Some(obj.color("m_rimLightColor", [0.0; 3])?)
    } else {
        None
    };
    let specular_color = if obj.has("m_specularColor") {
        Some(obj.color("m_specularColor", [0.0; 3])?)
    } else {
        None
    };
    Ok(StatusEffectInit {
        color_warp_intensity: obj.float("m_flColorWarpIntensity", 0.0)?,
        detail2_combo: obj.choice_of("m_nDetail2Combo", &DETAIL2_COMBOS, 0)?,
        detail2_blend_factor: obj.float("m_flDetail2BlendFactor", 0.0)?,
        detail2_scale: obj.float("m_flDetail2Scale", 1.0)?,
        rim_light_color,
        rim_light_scale: obj.float("m_flRimLightScale", 0.0)?,
        specular_color,
        specular_scale: obj.float("m_flSpecularScale", 0.0)?,
        specular_exponent: obj.float("m_flSpecularExponent", 0.0)?,
        specular_blend_to_full: obj.float("m_flSpecularBlendToFull", 0.0)?,
        specular_exponent_blend_to_full: obj.float("m_flSpecularExponentBlendToFull", 0.0)?,
        metalness_blend_to_full: obj.float("m_flMetalnessBlendToFull", 0.0)?,
        self_illum_blend_to_full: obj.float("m_flSelfIllumBlendToFull", 0.0)?,
        diffuse_warp_blend_to_full: obj.float("m_flDiffuseWarpBlendToFull", 0.0)?,
        ambient_scale: obj.float("m_flAmbientScale", 0.0)?,
        env_map_intensity: obj.float("m_flEnvMapIntensity", 0.0)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kv3::Value;

    #[test]
    fn invalid_numeric_set_method_lists_the_named_choices() {
        let data = Value::object([("m_nSetMethod", -1)]);
        let value = Initializer::read("C_INIT_InitFloat", &Obj::new(&data).unwrap(), 66, 0);
        assert_eq!(
            value.unwrap_err().to_string(),
            concat!(
                "vpcf: m_nSetMethod is not one of [\"PARTICLE_SET_REPLACE_VALUE\", ",
                "\"PARTICLE_SET_SCALE_INITIAL_VALUE\", \"PARTICLE_SET_ADD_TO_INITIAL_VALUE\", ",
                "\"PARTICLE_SET_RAMP_CURRENT_VALUE\", \"PARTICLE_SET_SCALE_CURRENT_VALUE\", ",
                "\"PARTICLE_SET_ADD_TO_CURRENT_VALUE\"]",
            )
        );
    }

    #[test]
    fn invalid_initializer_parameters_are_reported_in_read_order() {
        for (class, first_key, second_key, second_value, expected) in [
            (
                "C_INIT_PositionPlaceOnGround",
                "m_nPreserveOffsetCP",
                "m_flOffset",
                "bad",
                "vpcf: m_nPreserveOffsetCP 99 is outside -1..=63",
            ),
            (
                "C_INIT_PositionWarp",
                "m_nScaleControlPointNumber",
                "m_nRadiusComponent",
                "bad",
                "vpcf: m_nScaleControlPointNumber 99 is outside -1..=63",
            ),
        ] {
            let data = Value::object([
                (first_key, Value::from(99)),
                (second_key, second_value.into()),
            ]);
            let value = Initializer::read(class, &Obj::new(&data).unwrap(), 66, 0);
            assert_eq!(value.unwrap_err().to_string(), expected);
        }
    }

    #[test]
    fn invalid_hitbox_set_is_reported_before_invalid_control_point() {
        let data = Value::object([("m_HitboxSetName", 1), ("m_nControlPointNumber", 99)]);
        let value = Initializer::read("C_INIT_SetHitboxToModel", &Obj::new(&data).unwrap(), 66, 0);
        assert_eq!(
            value.unwrap_err().to_string(),
            "vpcf: m_HitboxSetName is not a string"
        );
    }
}
