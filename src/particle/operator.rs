//! Operators: what a particle does each step; force generators: what pushes it.

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::coords::max_ordered;
use crate::error::{Result, malformed};
use crate::kv3::Value;

use super::field::{Field, SetMethod};
use super::function::FadeTimeModifiers;
use super::initializer::TraceMiss;
use super::input::{FloatInput, VectorInput};
use super::models::{LockToBone, model_control_point, set_name};
use super::noise::CurlNoise;
use super::path::{MaintainPath, Path};
use super::pre_emission::VectorComponent;
use super::read::{MAX_CONTROL_POINT, MAX_NAME, Obj, WHAT};
use super::transform::{ControlPoint, Transform};

/// An operator class.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub enum Operator {
    /// `C_OP_BasicMovement`: Verlet motion under gravity, drag and the system's forces.
    BasicMovement {
        /// Gravity.
        gravity: VectorInput,
        /// The share of the speed lost each thirtieth of a second.
        drag: FloatInput,
        /// How many times at most the system's constraints run after the move.
        max_constraint_passes: u8,
    },
    /// `C_OP_Decay`: kills a particle past its lifetime.
    Decay {
        /// Kills a rope's particle only with the two after it.
        rope: bool,
    },
    /// `C_OP_InterpolateRadius`: the radius from a scale of the initial one to another.
    InterpolateRadius {
        /// The window, as shares of the lifetime.
        time: [f32; 2],
        /// The scale at its start.
        start_scale: FloatInput,
        /// The scale at its end.
        end_scale: FloatInput,
        /// Smoothstep rather than the bias.
        ease: bool,
        /// The bias (0.5 linear).
        bias: f32,
    },
    /// `C_OP_PositionLock`: particles follow a transform's moves.
    PositionLock(Box<PositionLock>),
    /// `C_OP_MovementRigidAttachToCP`: maps a vector offset into a control point's frame.
    RigidAttachToControlPoint {
        /// The origin and basis the offset attaches to.
        control_point: ControlPoint,
        /// An optional component of another control point's position that scales the offset.
        scale: Option<(ControlPoint, u8)>,
        /// The field that holds the offset.
        input: Field,
        /// The field that receives the resulting position.
        output: Field,
        /// Whether the offset turns with the attachment's basis.
        local: bool,
    },
    /// `C_OP_FadeInSimple`: an attribute fades in over a share of the lifetime.
    FadeInSimple {
        /// The share.
        time: f32,
        /// The attribute.
        field: Field,
    },
    /// `C_OP_FadeOutSimple`: an attribute fades out over a share of the lifetime.
    FadeOutSimple {
        /// The share.
        time: f32,
        /// The attribute.
        field: Field,
    },
    /// `C_OP_FadeOut`: the alpha fades out over a random time.
    FadeOut {
        /// The time's low end.
        min: f32,
        /// High end.
        max: f32,
        /// The exponent of the draw.
        exponent: f32,
        /// Times as shares of the lifetime.
        proportional: bool,
        /// Smoothstep.
        ease: bool,
    },
    /// `C_OP_FadeAndKill`: the alpha fades in and out over the lifetime, the particle dies at its
    /// end.
    FadeAndKill {
        /// When the fade in starts and ends.
        fade_in: [f32; 2],
        /// When the fade out starts and ends.
        fade_out: [f32; 2],
        /// The alpha's share at the start.
        start_alpha: f32,
        /// The alpha's share at the end.
        end_alpha: f32,
    },
    /// `C_OP_ColorInterpolate`: the colour moves to another.
    ColorInterpolate {
        /// The colour reached.
        fade: [f32; 3],
        /// The window, as shares of the lifetime.
        time: [f32; 2],
        /// The attribute.
        field: Field,
        /// Smoothstep.
        ease: bool,
    },
    /// `C_OP_RampScalarLinearSimple`: an attribute changes at a rate within a window.
    RampScalarLinearSimple {
        /// Per second.
        rate: f32,
        /// The window, as shares of the lifetime.
        time: [f32; 2],
        /// The attribute.
        field: Field,
    },
    /// `C_OP_RampScalarLinear`: an attribute changes at a random rate within a random window.
    RampScalarLinear {
        /// The rate's range.
        rate: [f32; 2],
        /// The window's start range.
        start: [f32; 2],
        /// The window's end range.
        end: [f32; 2],
        /// The window as shares of the lifetime.
        proportional: bool,
        /// The attribute.
        field: Field,
    },
    /// `C_OP_RampScalarSpline`: an attribute changes at a random rate, biased over a random
    /// window.
    RampScalarSpline {
        /// The rate's range.
        rate: [f32; 2],
        /// The window's start range.
        start: [f32; 2],
        /// The window's end range.
        end: [f32; 2],
        /// The bias over the window (0.5 linear).
        bias: f32,
        /// The window as shares of the lifetime.
        proportional: bool,
        /// The rate rises to the window's middle and falls back.
        ease_out: bool,
        /// The attribute.
        field: Field,
    },
    /// `C_OP_SpinUpdate`: the roll turns at the roll speed.
    SpinUpdate,
    /// `C_OP_Spin`: the roll turns at a rate.
    Spin {
        /// The rate.
        rate_degrees: i32,
        /// The least rate.
        min_rate_degrees: i32,
        /// The share of the lifetime it slows to a stop over (0 never).
        stop_time: f32,
    },
    /// `C_OP_OscillateVector`: a vector attribute oscillates.
    OscillateVector(Box<Oscillate>),
    /// `C_OP_VectorNoise`: a vector attribute from noise at the particle's position.
    VectorNoise {
        /// The attribute.
        field: Field,
        /// The output's low corner.
        min: [f32; 3],
        /// High corner.
        max: [f32; 3],
        /// Noise frequency in space.
        scale: f32,
        /// Noise frequency in time.
        time_scale: f32,
        /// Added per second rather than set.
        additive: bool,
    },
    /// `C_OP_SetFloat`: an attribute from an input each step.
    SetFloat {
        /// The attribute.
        field: Field,
        /// The value.
        value: FloatInput,
        /// How it is written.
        set_method: SetMethod,
        /// How far it moves to it.
        lerp: FloatInput,
    },
    /// `C_OP_SetVec`: a vector attribute from an input each step.
    SetVec {
        /// The attribute.
        field: Field,
        /// The value.
        value: VectorInput,
        /// How it is written.
        set_method: SetMethod,
        /// How far it moves to it.
        lerp: FloatInput,
        /// Normalized.
        normalized: bool,
    },
    /// `C_OP_OrientTo2dDirection`: the roll follows the velocity on the ground plane.
    OrientTo2dDirection {
        /// Added to the angle, in degrees.
        offset_degrees: f32,
        /// How far the roll moves to it.
        strength: f32,
        /// The attribute.
        field: Field,
    },
    /// `C_OP_MaxVelocity`: the speed bounded.
    MaxVelocity {
        /// At most this.
        max: FloatInput,
        /// At least this.
        min: FloatInput,
    },
    /// `C_OP_SetChildControlPoints`: the children's control points from particles.
    SetChildControlPoints(ControlPointsFromParticles),
    /// `C_OP_SetControlPointsToParticle`: the system's own control points from particles.
    SetControlPointsToParticle(ControlPointsFromParticles),
    /// `C_OP_SetPerChildControlPoint`: one control point of each child from one particle each.
    SetPerChildControlPoint {
        /// The children's group.
        group: i32,
        /// The control point.
        control_point: ControlPoint,
        /// How many children.
        count: i32,
        /// The particle of the first child.
        first: FloatInput,
        /// Particles between children.
        increment: FloatInput,
        /// As many children as particles.
        per_particle: bool,
        /// Orientation from the velocity.
        orientation: bool,
    },
    /// `C_OP_CPOffsetToPercentageBetweenCPs`: a control point set off from another by how far
    /// a third has come from a start control point to an end one.
    CpOffsetToPercentage(Box<CpOffset>),
    /// `C_OP_AlphaDecay`: kills a particle whose alphas fall to a least one.
    AlphaDecay {
        /// The least alpha.
        min_alpha: f32,
    },
    /// `C_OP_DampenToCP`: particles slow down near a control point.
    DampenToCp {
        /// The control point.
        control_point: ControlPoint,
        /// The distance within which they slow.
        range: f32,
        /// The power of the falloff.
        scale: f32,
    },
    /// `C_OP_LerpEndCapScalar`: an attribute moves to a value over a time from the end cap on.
    LerpEndCapScalar {
        /// The attribute.
        field: Field,
        /// The value.
        output: f32,
        /// The time.
        lerp_time: f32,
    },
    /// `C_OP_Orient2DRelToCP`: an angle turns to face away from a control point on the ground
    /// plane.
    Orient2dRelToCp {
        /// The control point.
        control_point: ControlPoint,
        /// The attribute.
        field: Field,
        /// Added to the angle, in degrees.
        offset_degrees: f32,
        /// How far it turns each step.
        spin_strength: f32,
    },
    /// `C_OP_ClampScalar`: an attribute held within bounds.
    ClampScalar {
        /// The attribute.
        field: Field,
        /// The least value.
        min: FloatInput,
        /// The largest.
        max: FloatInput,
    },
    /// `C_OP_DistanceToTransform` (`C_OP_DistanceToCP` before `vpcf49`): an attribute from the
    /// distance to a transform.
    DistanceToTransform(Box<DistanceToTransform>),
    /// `C_OP_EndCapTimedDecay`: kills every particle a time into the end cap.
    EndCapTimedDecay {
        /// The time.
        decay_time: FloatInput,
    },
    /// `C_OP_MovementPlaceOnGround`: particles kept on the ground below them.
    MovementPlaceOnGround(Box<GroundMovement>),
    /// `C_OP_InheritFromParentParticles`: an attribute copied from the parent system's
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
    },
    /// `C_OP_MoveToHitbox`: particles move to their place on the model at a control point.
    MoveToHitbox {
        /// The model's control point.
        control_point: ControlPoint,
        /// The window of the move, as ages in seconds (an end of 0 never ends).
        lifetime: [f32; 2],
        /// The share of the move the previous position follows.
        previous_scale: f32,
        /// A constant share each step (`interpolation`) rather than one growing over the window.
        constant: bool,
        /// That share.
        interpolation: FloatInput,
    },
    /// `C_OP_LockToSavedSequentialPath`: particles moved as the point of the path they were
    /// made at (saved by `C_INIT_CreateSequentialPath`) moves.
    LockToSavedSequentialPath {
        /// The path runs through every control point from the start to the end.
        pairs: bool,
        /// The path.
        path: Path,
    },
    /// `C_OP_MaintainSequentialPath`: particles pulled to evenly spaced points of a path.
    MaintainSequentialPath(Box<MaintainPath>),
    /// `C_OP_MovementRotateParticleAroundAxis` (its transform the control point `m_nCP` before
    /// `vpcf50`): particles turned about an axis through a transform.
    MovementRotateParticleAroundAxis {
        /// The axis.
        axis: VectorInput,
        /// Degrees a second.
        rate: FloatInput,
        /// Where the axis goes through.
        transform: Transform,
        /// The axis is in the transform's frame.
        local: bool,
    },
    /// `C_OP_OscillateScalarSimple`: an attribute oscillates with the system's age.
    OscillateScalarSimple {
        /// The attribute.
        field: Field,
        /// The rate.
        rate: f32,
        /// The frequency.
        frequency: f32,
        /// The phase's multiplier.
        multiplier: f32,
        /// The phase's offset.
        offset: f32,
    },
    /// `C_OP_PercentageBetweenTransforms` (`C_OP_PercentageBetweenCPs` before `vpcf49`): an
    /// attribute from how far a particle has come from one transform to another.
    PercentageBetweenTransforms(Box<PercentageBetween>),
    /// `C_OP_SpinYaw`: the yaw turns at a rate.
    SpinYaw {
        /// The rate.
        rate_degrees: i32,
        /// The least rate.
        min_rate_degrees: i32,
        /// The share of the lifetime it slows to a stop over (0 never).
        stop_time: f32,
    },
    /// `C_OP_RampScalarSplineSimple`: an attribute changes at a rate eased over a window.
    RampScalarSplineSimple {
        /// Per second.
        rate: f32,
        /// The window.
        time: [f32; 2],
        /// The attribute.
        field: Field,
        /// The rate rises to the window's middle and falls back.
        ease_out: bool,
    },
    /// `C_OP_Noise`: an attribute from noise at the particle's position.
    Noise {
        /// The attribute; angles in degrees.
        field: Field,
        /// The output's low end.
        min: FloatInput,
        /// High end.
        max: FloatInput,
        /// Noise frequency in space.
        scale: f32,
        /// Noise frequency in time.
        time_scale: f32,
        /// Added per second rather than set.
        additive: bool,
    },
    /// `C_OP_RadiusDecay`: kills a particle whose radius falls to a least one.
    RadiusDecay {
        /// The least radius.
        min_radius: f32,
    },
    /// `C_OP_RemapDirectionToCPToVector`: a vector attribute from the direction from a control
    /// point to the particle, turned about an axis (the direction a hook's head points).
    RemapDirectionToTransformToVector {
        /// The control point.
        transform: Transform,
        /// The attribute (the normal when the file says none).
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
    /// `C_OP_RemapSpeed`: a scalar attribute from a particle's speed.
    RemapSpeed {
        /// The output scalar.
        field: Field,
        /// Particle speed range, in world units per second.
        input: [f32; 2],
        /// The scalar values at the ends of that range.
        output: [f32; 2],
    },
    /// `C_OP_RemapCPVelocityToVector`: a vector attribute from a control point's velocity.
    RemapCpVelocityToVector {
        /// The control point.
        control_point: ControlPoint,
        /// The attribute.
        field: Field,
        /// Times this.
        scale: f32,
        /// Its direction only.
        normalize: bool,
    },
    /// `C_OP_RemapVelocityToVector`: a vector attribute from the particle's velocity.
    RemapVelocityToVector {
        /// The attribute.
        field: Field,
        /// Times this.
        scale: f32,
        /// Its direction only.
        normalize: bool,
    },
    /// `C_OP_RestartAfterDuration`: the system (or its children of a group) starts over
    /// after a random duration.
    RestartAfterDuration {
        /// The duration's range.
        duration: [f32; 2],
        /// A control point component that scales the duration, if any.
        control_point: Option<(ControlPoint, u8)>,
        /// The children's group.
        group: i32,
        /// Only the children of the group start over.
        only_children: bool,
    },
    /// `C_OP_RemapParticleCountOnScalarEndCap`: once the end cap begins, an attribute from
    /// each particle's place in order.
    RemapParticleCountOnScalarEndCap {
        /// The attribute.
        field: Field,
        /// The places mapped.
        input: [i32; 2],
        /// To these values.
        output: [f32; 2],
        /// Counted from the last.
        backwards: bool,
        /// How it is written.
        set_method: SetMethod,
    },
    /// `C_OP_LockToBone`: particles moved with the hitbox of the model a control point
    /// carries.
    LockToBone(Box<LockToBone>),
    /// A control point or transform's pitch, yaw and roll, or its forward direction as a normal.
    RemapOrientationToRotations {
        /// The oriented input, a control point in older formats.
        transform: Transform,
        /// The offset in degrees: pitch/yaw/roll for angles, roll/pitch/yaw for quaternions.
        rotation_offset: [f32; 3],
        /// `m_bUseQuat`: use roll/pitch/yaw offset order instead of pitch/yaw/roll.
        use_quaternion: bool,
        /// Write the forward direction into the normal instead of pitch, yaw and roll.
        write_normal: bool,
    },
    /// `C_OP_SetToCP`: snap position and previous position to a control point plus an offset.
    /// VRF Particles/Operators/SetToCP.cs:33-34 fills both columns (revision
    /// 81f3ff8daf4a5d69862b0e0cda1f981e6205890d).
    SetToControlPoint {
        /// The control point followed.
        control_point: ControlPoint,
        /// The displacement from that control point.
        offset: [f32; 3],
        /// The displacement is in the control point's frame instead of the world's.
        local: bool,
    },
    /// `C_OP_NormalLock`: rotate normals by a control point's change of orientation.
    NormalLock {
        /// The control point followed.
        control_point: ControlPoint,
    },
    /// A class this crate does not read.
    Unsupported(String),
    /// `C_OP_OscillateScalar`: a scalar attribute oscillates over a time window.
    OscillateScalar(Box<ScalarOscillation>),
    /// `C_OP_FadeIn`: alpha fades in over a random duration.
    FadeIn {
        /// Minimum and maximum fade duration.
        time: [f32; 2],
        /// Exponent of the random draw.
        exponent: f32,
        /// Durations are fractions of the particle's lifetime.
        proportional: bool,
        /// Time offset and scale for the operator's fades.
        fade_time: FadeTimeModifiers,
    },
    /// `C_OP_LerpScalar`: a scalar attribute moves toward an input value over a time window.
    LerpScalar {
        /// The attribute.
        field: Field,
        /// The target value.
        target: FloatInput,
        /// Start and end of the window.
        time: [f32; 2],
    },
    /// `C_OP_DistanceCull`: kills particles by distance from a control point plus an offset.
    DistanceCull {
        /// The centre's control point.
        control_point: ControlPoint,
        /// The displacement from that control point.
        offset: [f32; 3],
        /// The distance threshold.
        distance: FloatInput,
        /// Cull inside the threshold.
        inside: bool,
        /// The vector attribute used as the particle's location.
        field: Field,
    },
    /// `C_OP_InheritFromParentParticlesV2`: update an attribute from a parent particle.
    InheritFromParentParticlesV2(Box<ParentParticleInheritance>),
    /// `C_OP_SnapshotRigidSkinToBones`: move snapshot particles with their rigid bone bindings.
    SnapshotRigidSkinToBones {
        /// The control point carrying the model.
        control_point: ControlPoint,
        /// Rotate normals.
        transform_normals: bool,
        /// Scale radii.
        transform_radii: bool,
    },
    /// `C_OP_SnapshotSkinToBones`: update particles skinned to the bones of a model.
    SnapshotSkinToBones {
        /// The control point carrying the model.
        control_point: ControlPoint,
        /// Rotate normals.
        transform_normals: bool,
        /// Scale radii.
        transform_radii: bool,
        /// Start and end of the lifetime fade.
        lifetime_fade: [f32; 2],
        /// Displacements above this threshold are treated as jumps.
        jump_threshold: f32,
        /// Scale applied to the previous position update.
        previous_scale: f32,
    },
    /// `C_OP_SetControlPointsToModelParticles`: drive control points from model particles.
    SetControlPointsToModelParticles(Box<ModelParticleControlPoints>),
    /// `C_OP_RemapCPtoScalar`: write a remapped control point component into an attribute.
    RemapCpToScalar(Box<CpToScalar>),
}

/// `C_OP_OscillateScalar`'s parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct ScalarOscillation {
    /// The attribute.
    pub field: Field,
    /// Minimum and maximum rate.
    pub rate: [f32; 2],
    /// Minimum and maximum frequency.
    pub frequency: [f32; 2],
    /// The oscillator's multiplier.
    pub multiplier: f32,
    /// The oscillator's starting phase.
    pub phase: f32,
    /// Use normalized particle age for the oscillator.
    pub proportional: bool,
    /// Use normalized particle age for the time window.
    pub proportional_window: bool,
    /// Minimum and maximum start time.
    pub start: [f32; 2],
    /// Minimum and maximum end time.
    pub end: [f32; 2],
    /// Time offset and scale for the operator's fades.
    pub fade_time: FadeTimeModifiers,
}

/// `C_OP_InheritFromParentParticlesV2`'s parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct ParentParticleInheritance {
    /// The attribute copied from the parent.
    pub field: Field,
    /// How much of the parent's value is inherited.
    pub scale: FloatInput,
    /// Parent particle index increment.
    pub increment: FloatInput,
    /// How far the child's value moves toward the inherited one.
    pub interpolation: FloatInput,
    /// Sub-sample the parent particles.
    pub subsample: bool,
    /// Distribute the choice of parent particles at random.
    pub random: bool,
    /// Start from the last parent particle and count back.
    pub reverse: bool,
    /// How to handle a missing or dead parent particle.
    pub missing_parent: MissingParentBehavior,
}

/// What inheritance does when the source particle dies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub enum MissingParentBehavior {
    /// Leave the child unchanged.
    DoNothing,
    /// Kill the child particle.
    Kill,
    /// Use the next parent particle.
    FindNew,
    /// Use a new particle at the same index when available.
    SameIndex,
}

impl MissingParentBehavior {
    fn read(obj: &Obj<'_>) -> Result<Self> {
        let key = "m_nMissingParentBehavior";
        let Some(value) = obj.get(key) else {
            return Ok(Self::DoNothing);
        };
        let number = match value {
            Value::String(name) => match name.as_str() {
                "MISSING_PARENT_DO_NOTHING" => Some(-1),
                "MISSING_PARENT_KILL" => Some(0),
                "MISSING_PARENT_FIND_NEW" => Some(1),
                "MISSING_PARENT_SAME_INDEX" => Some(2),
                number => number.parse().ok(),
            },
            _ => value.as_i64(),
        };
        match number {
            Some(-1 | 4_294_967_295) => Ok(Self::DoNothing),
            Some(0) => Ok(Self::Kill),
            Some(1) => Ok(Self::FindNew),
            Some(2) => Ok(Self::SameIndex),
            _ => Err(malformed(WHAT, format!("{key} {value:?} is not known"))),
        }
    }
}

/// `C_OP_SetControlPointsToModelParticles`' parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct ModelParticleControlPoints {
    /// The first control point written.
    pub first_control_point: ControlPoint,
    /// The number of control points to write.
    pub count: u8,
    /// The index of the first source particle.
    pub first_source: i32,
    /// The hitbox set.
    pub hitbox_set: String,
    /// The model attachment.
    pub attachment_name: String,
    /// Use skinning in place of hitboxes.
    pub skin: bool,
    /// Follow the named attachment.
    pub attachment: bool,
}

/// `C_OP_RemapCPtoScalar`'s parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct CpToScalar {
    /// The input control point.
    pub control_point: ControlPoint,
    /// The input component.
    pub component: VectorComponent,
    /// The destination attribute.
    pub field: Field,
    /// The source range.
    pub input_range: [f32; 2],
    /// The destination range.
    pub output_range: [f32; 2],
    /// Emitter lifetime window in seconds (negative endpoints disable the bound).
    pub time: [f32; 2],
    /// Interpolation scale.
    pub interpolation: f32,
    /// How the value is written.
    pub set_method: SetMethod,
}

/// `C_OP_PercentageBetweenTransforms`' parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct PercentageBetween {
    /// The attribute.
    pub field: Field,
    /// The shares mapped.
    pub input: [f32; 2],
    /// To these values, clamped.
    pub output: [f32; 2],
    /// Where the way starts.
    pub start: Transform,
    /// Where it ends.
    pub end: Transform,
    /// How it is written.
    pub set_method: SetMethod,
    /// Only shares within the input.
    pub active_range: bool,
    /// The share is the distance from the start over the way's length, not the projection on it.
    pub radial: bool,
}

/// `C_OP_DistanceToTransform`'s parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct DistanceToTransform {
    /// The attribute.
    pub field: Field,
    /// The distances mapped.
    pub input: [FloatInput; 2],
    /// To these values.
    pub output: [FloatInput; 2],
    /// Where the distance is from.
    pub transform: Transform,
    /// How it is written.
    pub set_method: SetMethod,
    /// Only distances within the input.
    pub active_range: bool,
    /// The value is added to the attribute.
    pub additive: bool,
    /// The distance's scale per axis.
    pub component_scale: VectorInput,
}

/// `C_OP_MovementPlaceOnGround`'s parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct GroundMovement {
    /// How far above the ground it stays.
    pub offset: FloatInput,
    /// The longest trace.
    pub max_trace_length: f32,
    /// How far a reference control point moves before the ground is traced again.
    pub tolerance: f32,
    /// Which way the trace goes.
    pub direction: VectorInput,
    /// How far behind the particle the trace starts.
    pub trace_offset: f32,
    /// Over how long a particle moves to the ground found (0 at once).
    pub lerp_rate: f32,
    /// Control points whose moves trace the ground again, if any.
    pub references: [Option<ControlPoint>; 2],
    /// A control point whose move over the tolerance is the share of the move to the ground,
    /// if any.
    pub lerp_control_point: Option<ControlPoint>,
    /// What a trace that misses does.
    pub miss: TraceMiss,
    /// The ground's normal is written, and the offset is along it.
    pub set_normal: bool,
    /// The offset is times the radius.
    pub scale_offset: bool,
    /// A control point whose height below the particle's start is kept as offset, if any.
    pub preserve_offset: Option<ControlPoint>,
}

/// `C_OP_CPOffsetToPercentageBetweenCPs`' parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct CpOffset {
    /// Where the way starts.
    pub start: ControlPoint,
    /// Where it ends.
    pub end: ControlPoint,
    /// What has come along it.
    pub input: ControlPoint,
    /// What the output is set off from.
    pub origin: ControlPoint,
    /// What is set.
    pub output: ControlPoint,
    /// The share of the way mapped to 0..1 (may run backwards).
    pub input_range: [f32; 2],
    /// The bias of that mapping (0.5 linear).
    pub bias: f32,
    /// The share is the distance from the start over the way's length, not the projection on it.
    pub radial: bool,
    /// The offset is in shares of the way's length.
    pub scale_offset: bool,
    /// The offset at a share of 1.
    pub offset: [f32; 3],
}
/// `C_OP_PositionLock`'s parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct PositionLock {
    /// What is followed.
    pub transform: Transform,
    /// The window's start, low and high and the draw's exponent, as shares of the lifetime
    /// (1 or more: locked for life).
    pub start: [f32; 3],
    /// The window's end, likewise.
    pub end: [f32; 3],
    /// The distance over which the lock fades (0 none).
    pub range: f32,
    /// The bias of that fade.
    pub range_bias: FloatInput,
    /// A move longer than this is followed whole, as a teleport.
    pub jump_threshold: f32,
    /// The share of the move the previous position follows.
    pub previous_scale: f32,
    /// Rotations are followed too.
    pub lock_rotation: bool,
    /// The move's scale per axis.
    pub scale: VectorInput,
    /// The attribute moved.
    pub output: Field,
    /// Its previous value moved with it.
    pub output_previous: Field,
}

/// `C_OP_OscillateVector`'s parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Oscillate {
    /// The attribute.
    pub field: Field,
    /// The rate's low corner.
    pub rate_min: [f32; 3],
    /// High corner.
    pub rate_max: [f32; 3],
    /// The frequency's low corner.
    pub frequency_min: [f32; 3],
    /// High corner.
    pub frequency_max: [f32; 3],
    /// The phase's multiplier.
    pub multiplier: FloatInput,
    /// The phase's offset.
    pub offset: FloatInput,
    /// The rate's scale.
    pub rate_scale: FloatInput,
    /// The phase follows the share of the lifetime rather than the system's age.
    pub proportional: bool,
    /// The window is a share of the lifetime.
    pub proportional_window: bool,
    /// The window's start range.
    pub start: [f32; 2],
    /// The window's end range.
    pub end: [f32; 2],
    /// A position's oscillation moves its previous position too.
    pub offset_position: bool,
}

/// Which control points take which particles' positions.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct ControlPointsFromParticles {
    /// The children's group, for children's control points.
    pub group: i32,
    /// The first control point set.
    pub first_control_point: ControlPoint,
    /// How many.
    pub count: u8,
    /// The particle of the first.
    pub first_source: FloatInput,
    /// Counted from the last particle.
    pub reverse: bool,
    /// Orientation from the velocity.
    pub orientation: bool,
}

/// A force generator class.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub enum Force {
    /// `C_OP_AttractToControlPoint`: a pull to a transform falling off with distance.
    AttractToControlPoint {
        /// What pulls.
        transform: Transform,
        /// The force.
        amount: FloatInput,
        /// The falloff's power.
        falloff: f32,
        /// Closer than this the force is that at distance 1.
        min_distance: FloatInput,
        /// The force per axis.
        component_scale: [f32; 3],
    },
    /// `C_OP_RandomForce`: a random push each step.
    RandomForce {
        /// Low corner.
        min: [f32; 3],
        /// High corner.
        max: [f32; 3],
    },
    /// `C_OP_CurlNoiseForce`: a push from noise at the particle's place.
    CurlNoise(Box<CurlNoise>),
    /// `C_OP_TwistAroundAxis`: a push around an axis through a control point.
    TwistAroundAxis {
        /// The push.
        amount: f32,
        /// The axis.
        axis: [f32; 3],
        /// The axis is in a control point's frame.
        local: bool,
        /// The control point the axis goes through.
        control_point: ControlPoint,
        /// The control point whose frame a local axis is in (0 below behaviour version 3).
        axis_control_point: ControlPoint,
    },
    /// A class this crate does not read.
    Unsupported(String),
}

impl Operator {
    pub(super) fn read(class: &str, obj: &Obj<'_>) -> Result<Self> {
        type Group = fn(&str, &Obj<'_>) -> Result<Option<Operator>>;
        let groups: [Group; 8] = [
            Self::read_life,
            Self::read_motion,
            Self::read_end,
            Self::read_follow,
            Self::read_paths,
            Self::read_remaps,
            Self::read_scalar,
            Self::read_snapshot_and_model,
        ];
        for group in groups {
            if let Some(op) = group(class, obj)? {
                return Ok(op);
            }
        }
        Ok(match class {
            "C_OP_SetFloat" => Self::SetFloat {
                field: obj.field("m_nOutputField", Field::RADIUS)?,
                value: FloatInput::read(obj, "m_InputValue", 0.0)?,
                set_method: SetMethod::from_index(obj.choice(
                    "m_nSetMethod",
                    &SetMethod::NAMES,
                    0,
                )?),
                lerp: FloatInput::read(obj, "m_Lerp", 1.0)?,
            },
            "C_OP_SetVec" => Self::SetVec {
                field: obj.field("m_nOutputField", Field::COLOR)?,
                value: VectorInput::read(obj, "m_InputValue", [0.0; 3])?,
                set_method: SetMethod::from_index(obj.choice(
                    "m_nSetMethod",
                    &SetMethod::NAMES,
                    0,
                )?),
                lerp: FloatInput::read(obj, "m_Lerp", 1.0)?,
                normalized: obj.bool("m_bNormalizedOutput", false)?,
            },
            "C_OP_VectorNoise" => Self::VectorNoise {
                field: obj.field("m_nFieldOutput", Field::COLOR)?,
                min: obj.vec3("m_vecOutputMin", [0.0; 3])?,
                max: obj.vec3("m_vecOutputMax", [1.0; 3])?,
                scale: obj.float("m_fl4NoiseScale", 0.1)?,
                time_scale: obj.float("m_flNoiseAnimationTimeScale", 0.0)?,
                additive: obj.bool("m_bAdditive", false)?,
            },
            "C_OP_OscillateVector" => Self::OscillateVector(Box::new(oscillate(obj)?)),
            "C_OP_SetChildControlPoints" => Self::SetChildControlPoints(from_particles(obj)?),
            "C_OP_SetControlPointsToParticle" if !obj.has("m_nSetParent") => {
                Self::SetControlPointsToParticle(from_particles(obj)?)
            }
            "C_OP_SetPerChildControlPoint" => per_child(obj)?,
            "C_OP_CPOffsetToPercentageBetweenCPs" => {
                Self::CpOffsetToPercentage(Box::new(cp_offset(obj)?))
            }
            other => Self::Unsupported(other.to_owned()),
        })
    }

    fn read_scalar(class: &str, obj: &Obj<'_>) -> Result<Option<Self>> {
        Ok(Some(match class {
            "C_OP_OscillateScalar" => Self::OscillateScalar(Box::new(scalar_oscillation(obj)?)),
            "C_OP_FadeIn" => Self::FadeIn {
                time: [
                    obj.float("m_flFadeInTimeMin", 0.25)?,
                    obj.float("m_flFadeInTimeMax", 0.25)?,
                ],
                exponent: obj.float("m_flFadeInTimeExp", 1.0)?,
                proportional: obj.bool("m_bProportional", true)?,
                fade_time: FadeTimeModifiers::read(obj)?,
            },
            "C_OP_LerpScalar" => Self::LerpScalar {
                field: obj.field("m_nFieldOutput", Field::RADIUS)?,
                target: FloatInput::read(obj, "m_flOutput", 1.0)?,
                time: [
                    obj.float("m_flStartTime", 0.0)?,
                    obj.float("m_flEndTime", 1.0)?,
                ],
            },
            "C_OP_RemapCPtoScalar" => Self::RemapCpToScalar(Box::new(cp_to_scalar(obj)?)),
            "C_OP_DistanceCull" => Self::DistanceCull {
                control_point: obj.control_point("m_nControlPoint", 0)?,
                offset: obj.vec3("m_vecPointOffset", [0.0; 3])?,
                distance: FloatInput::read(obj, "m_flDistance", 0.0)?,
                inside: obj.bool("m_bCullInside", false)?,
                field: obj.field("m_nAttribute", Field::POSITION)?,
            },
            _ => return Ok(None),
        }))
    }

    fn read_snapshot_and_model(class: &str, obj: &Obj<'_>) -> Result<Option<Self>> {
        Ok(Some(match class {
            "C_OP_SnapshotRigidSkinToBones" => Self::SnapshotRigidSkinToBones {
                control_point: obj.control_point("m_nControlPointNumber", 0)?,
                transform_normals: obj.bool("m_bTransformNormals", false)?,
                transform_radii: obj.bool("m_bTransformRadii", false)?,
            },
            "C_OP_SnapshotSkinToBones" => Self::SnapshotSkinToBones {
                control_point: obj.control_point("m_nControlPointNumber", 0)?,
                transform_normals: obj.bool("m_bTransformNormals", false)?,
                transform_radii: obj.bool("m_bTransformRadii", false)?,
                lifetime_fade: [
                    obj.float("m_flLifeTimeFadeStart", 1.0)?,
                    obj.float("m_flLifeTimeFadeEnd", 1.0)?,
                ],
                jump_threshold: obj.float("m_flJumpThreshold", 100.0)?,
                previous_scale: obj.float("m_flPrevPosScale", 1.0)?,
            },
            "C_OP_SetControlPointsToModelParticles" => {
                Self::SetControlPointsToModelParticles(Box::new(model_particle_points(obj)?))
            }
            "C_OP_InheritFromParentParticlesV2" => {
                Self::InheritFromParentParticlesV2(Box::new(ParentParticleInheritance {
                    field: obj.field("m_nFieldOutput", Field::RADIUS)?,
                    scale: FloatInput::read(obj, "m_flScale", 1.0)?,
                    increment: FloatInput::read(obj, "m_nIncrement", 1.0)?,
                    interpolation: FloatInput::read(obj, "m_flInterpolation", 1.0)?,
                    subsample: obj.bool("m_bSubSample", false)?,
                    random: obj.bool("m_bRandomDistribution", false)?,
                    reverse: obj.bool("m_bReverse", false)?,
                    missing_parent: MissingParentBehavior::read(obj)?,
                }))
            }
            _ => return Ok(None),
        }))
    }

    /// The operators of a particle's life: its fades, ramps and death.
    fn read_life(class: &str, obj: &Obj<'_>) -> Result<Option<Self>> {
        Ok(Some(match class {
            "C_OP_Decay" => Self::Decay {
                rope: obj.bool("m_bRopeDecay", false)?,
            },
            "C_OP_InterpolateRadius" => Self::InterpolateRadius {
                time: [
                    obj.float("m_flStartTime", 0.0)?,
                    obj.float("m_flEndTime", 1.0)?,
                ],
                start_scale: FloatInput::read(obj, "m_flStartScale", 1.0)?,
                end_scale: FloatInput::read(obj, "m_flEndScale", 1.0)?,
                ease: obj.bool("m_bEaseInAndOut", false)?,
                bias: Some(obj.float("m_flBias", 0.5)?)
                    .filter(|b| *b != 0.0)
                    .unwrap_or(0.5),
            },
            "C_OP_FadeInSimple" => Self::FadeInSimple {
                time: obj.float("m_flFadeInTime", 0.25)?,
                field: obj.field("m_nFieldOutput", Field::ALPHA)?,
            },
            "C_OP_FadeOutSimple" => Self::FadeOutSimple {
                time: obj.float("m_flFadeOutTime", 0.25)?,
                field: obj.field("m_nFieldOutput", Field::ALPHA)?,
            },
            "C_OP_FadeOut" => fade_out(obj)?,
            "C_OP_FadeAndKill" => fade_and_kill(obj)?,
            "C_OP_ColorInterpolate" => Self::ColorInterpolate {
                fade: obj.color("m_ColorFade", [1.0; 3])?,
                time: [
                    obj.float("m_flFadeStartTime", 0.0)?,
                    obj.float("m_flFadeEndTime", 1.0)?,
                ],
                field: obj.field("m_nFieldOutput", Field::COLOR)?,
                ease: obj.bool("m_bEaseInOut", true)?,
            },
            "C_OP_RampScalarLinearSimple" => Self::RampScalarLinearSimple {
                rate: obj.float("m_Rate", 0.0)?,
                time: [
                    obj.float("m_flStartTime", 0.0)?,
                    obj.float("m_flEndTime", 1.0)?,
                ],
                field: obj.field("m_nField", Field::RADIUS)?,
            },
            "C_OP_RampScalarLinear" => Self::RampScalarLinear {
                rate: [obj.float("m_RateMin", 0.0)?, obj.float("m_RateMax", 0.0)?],
                start: [
                    obj.float("m_flStartTime_min", 0.0)?,
                    obj.float("m_flStartTime_max", 0.0)?,
                ],
                end: [
                    obj.float("m_flEndTime_min", 1.0)?,
                    obj.float("m_flEndTime_max", 1.0)?,
                ],
                proportional: obj.bool("m_bProportionalOp", true)?,
                field: obj.field("m_nField", Field::RADIUS)?,
            },
            _ => return Ok(None),
        }))
    }

    /// The operators of a particle's motion and turn.
    fn read_motion(class: &str, obj: &Obj<'_>) -> Result<Option<Self>> {
        Ok(Some(match class {
            "C_OP_BasicMovement" => Self::BasicMovement {
                gravity: VectorInput::read(obj, "m_Gravity", [0.0; 3])?,
                drag: FloatInput::read(obj, "m_fDrag", 0.0)?,
                max_constraint_passes: obj.int_clamped("m_nMaxConstraintPasses", 3, 0, 64)? as u8,
            },
            "C_OP_PositionLock" => Self::PositionLock(Box::new(position_lock(obj)?)),
            "C_OP_MovementRigidAttachToCP" => {
                let scale_point =
                    obj.int_in("m_nScaleControlPoint", -1, -1, i64::from(MAX_CONTROL_POINT))?;
                let scale_axis = obj.int_in("m_nScaleCPField", 0, 0, 2)? as u8;
                Self::RigidAttachToControlPoint {
                    control_point: obj.control_point("m_nControlPointNumber", 0)?,
                    scale: u8::try_from(scale_point)
                        .ok()
                        .and_then(ControlPoint::new)
                        .map(|point| (point, scale_axis)),
                    input: obj.field("m_nFieldInput", Field::POSITION_PREVIOUS)?,
                    output: obj.field("m_nFieldOutput", Field::POSITION)?,
                    local: obj.bool("m_bOffsetLocal", true)?,
                }
            }
            "C_OP_SpinUpdate" => Self::SpinUpdate,
            "C_OP_Spin" => Self::Spin {
                rate_degrees: obj.int_in("m_nSpinRateDegrees", 0, -(1 << 20), 1 << 20)? as i32,
                min_rate_degrees: obj.int_in("m_nSpinRateMinDegrees", 0, -(1 << 20), 1 << 20)?
                    as i32,
                stop_time: obj.float("m_fSpinRateStopTime", 0.0)?,
            },
            "C_OP_OrientTo2dDirection" if !obj.has("m_vecInput") => Self::OrientTo2dDirection {
                offset_degrees: obj.float("m_flRotOffset", 0.0)?,
                strength: obj.float("m_flSpinStrength", 1.0)?,
                field: obj.field("m_nFieldOutput", Field::ROLL)?,
            },
            "C_OP_MaxVelocity" => max_velocity(obj)?,
            "C_OP_MovementRotateParticleAroundAxis" => Self::MovementRotateParticleAroundAxis {
                axis: VectorInput::read(obj, "m_vecRotAxis", [0.0, 0.0, 1.0])?,
                rate: FloatInput::read(obj, "m_flRotRate", 180.0)?,
                transform: Transform::read(obj, "m_nCP", true)?,
                local: obj.bool("m_bLocalSpace", false)?,
            },
            "C_OP_SpinYaw" => Self::SpinYaw {
                rate_degrees: obj.int_in("m_nSpinRateDegrees", 0, -(1 << 20), 1 << 20)? as i32,
                min_rate_degrees: obj.int_in("m_nSpinRateMinDegrees", 0, -(1 << 20), 1 << 20)?
                    as i32,
                stop_time: obj.float("m_fSpinRateStopTime", 0.0)?,
            },
            "C_OP_OscillateScalarSimple" => Self::OscillateScalarSimple {
                field: obj.field("m_nField", Field::ALPHA)?,
                rate: obj.float("m_Rate", 0.0)?,
                frequency: obj.float("m_Frequency", 1.0)?,
                multiplier: obj.float("m_flOscMult", 2.0)?,
                offset: obj.float("m_flOscAdd", 0.5)?,
            },
            _ => return Ok(None),
        }))
    }

    /// The operators of paths and of a particle's place between control points.
    fn read_paths(class: &str, obj: &Obj<'_>) -> Result<Option<Self>> {
        Ok(Some(match class {
            "C_OP_LockToSavedSequentialPath" => Self::LockToSavedSequentialPath {
                pairs: obj.bool("m_bCPPairs", false)?,
                path: Path::read(obj, "m_PathParams")?,
            },
            "C_OP_MaintainSequentialPath" => {
                Self::MaintainSequentialPath(Box::new(MaintainPath::read(obj)?))
            }
            "C_OP_PercentageBetweenTransforms" | "C_OP_PercentageBetweenCPs" => {
                Self::PercentageBetweenTransforms(Box::new(percentage_between(class, obj)?))
            }
            "C_OP_LockToBone" => match LockToBone::read(obj)? {
                Some(lock) => Self::LockToBone(Box::new(lock)),
                None => Self::Unsupported(class.to_owned()),
            },
            "C_OP_RestartAfterDuration" => {
                let cp = obj.int_clamped("m_nCP", -1, -1, i64::from(MAX_CONTROL_POINT))?;
                let field = obj.int_clamped("m_nCPField", 0, -1, 2)?;
                Self::RestartAfterDuration {
                    duration: [
                        obj.float("m_flDurationMin", 0.0)?,
                        obj.float("m_flDurationMax", 1.0)?,
                    ],
                    control_point: u8::try_from(cp)
                        .ok()
                        .and_then(ControlPoint::new)
                        .zip(u8::try_from(field).ok()),
                    group: obj.int_in("m_nChildGroupID", 0, -1, 1 << 16)? as i32,
                    only_children: obj.bool("m_bOnlyChildren", false)?,
                }
            }
            _ => return Ok(None),
        }))
    }

    /// The operators that remap a velocity, a count or noise into an attribute.
    fn read_remaps(class: &str, obj: &Obj<'_>) -> Result<Option<Self>> {
        Ok(Some(match class {
            "C_OP_RampScalarSplineSimple" => Self::RampScalarSplineSimple {
                rate: obj.float("m_Rate", 0.0)?,
                time: [
                    obj.float("m_flStartTime", 0.0)?,
                    obj.float("m_flEndTime", 1.0)?,
                ],
                field: obj.field("m_nField", Field::RADIUS)?,
                ease_out: obj.bool("m_bEaseOut", false)?,
            },
            "C_OP_Noise" => Self::Noise {
                field: obj.field("m_nFieldOutput", Field::RADIUS)?,
                min: FloatInput::read(obj, "m_flOutputMin", 0.0)?,
                max: FloatInput::read(obj, "m_flOutputMax", 1.0)?,
                scale: obj.float("m_fl4NoiseScale", 0.1)?,
                time_scale: obj.float("m_flNoiseAnimationTimeScale", 0.0)?,
                additive: obj.bool("m_bAdditive", false)?,
            },
            "C_OP_RadiusDecay" => Self::RadiusDecay {
                min_radius: obj.float("m_flMinRadius", 1.0)?,
            },
            "C_OP_RemapCPOrientationToRotations" | "C_OP_RemapTransformOrientationToRotations" => {
                Self::RemapOrientationToRotations {
                    transform: Transform::read(obj, "m_nCP", true)?,
                    rotation_offset: obj.vec3("m_vecRotation", [0.0; 3])?,
                    use_quaternion: obj.bool("m_bUseQuat", false)?,
                    write_normal: obj.bool("m_bWriteNormal", false)?,
                }
            }
            "C_OP_SetToCP" => Self::SetToControlPoint {
                control_point: obj.control_point("m_nControlPointNumber", 0)?,
                offset: obj.vec3("m_vecOffset", [0.0; 3])?,
                local: obj.bool("m_bOffsetLocal", false)?,
            },
            "C_OP_NormalLock" => Self::NormalLock {
                control_point: obj.control_point("m_nControlPointNumber", 0)?,
            },
            "C_OP_RemapDirectionToCPToVector" => Self::RemapDirectionToTransformToVector {
                transform: Transform::read_member(
                    obj,
                    "m_TransformInput",
                    "m_nControlPointNumber",
                    true,
                )?,
                field: obj.field("m_nFieldOutput", Field::NORMAL)?,
                scale: obj.float("m_flScale", 1.0)?,
                offset_rotation_degrees: obj.float("m_flOffsetRot", 0.0)?,
                offset_axis: obj.vec3("m_vecOffsetAxis", [0.0; 3])?,
                normalize: obj.bool("m_bNormalize", false)?,
            },
            "C_OP_RemapSpeed" => Self::RemapSpeed {
                field: obj.field("m_nFieldOutput", Field::RADIUS)?,
                input: [
                    obj.float("m_flInputMin", 0.0)?,
                    obj.float("m_flInputMax", 1.0)?,
                ],
                output: [
                    obj.float("m_flOutputMin", 0.0)?,
                    obj.float("m_flOutputMax", 1.0)?,
                ],
            },
            "C_OP_RemapCPVelocityToVector" => Self::RemapCpVelocityToVector {
                control_point: obj.control_point("m_nControlPoint", 0)?,
                field: obj.field("m_nFieldOutput", Field::POSITION)?,
                scale: obj.float("m_flScale", 1.0)?,
                normalize: obj.bool("m_bNormalize", false)?,
            },
            "C_OP_RemapVelocityToVector" => Self::RemapVelocityToVector {
                field: obj.field("m_nFieldOutput", Field::POSITION)?,
                scale: obj.float("m_flScale", 1.0)?,
                normalize: obj.bool("m_bNormalize", false)?,
            },
            "C_OP_RemapParticleCountOnScalarEndCap" => Self::RemapParticleCountOnScalarEndCap {
                field: obj.field("m_nFieldOutput", Field::RADIUS)?,
                input: [
                    obj.int_clamped("m_nInputMin", 0, -(1 << 20), 1 << 20)? as i32,
                    obj.int_clamped("m_nInputMax", 1, -(1 << 20), 1 << 20)? as i32,
                ],
                output: [
                    obj.float("m_flOutputMin", 0.0)?,
                    obj.float("m_flOutputMax", 1.0)?,
                ],
                backwards: obj.bool("m_bBackwards", false)?,
                set_method: SetMethod::from_index(obj.choice(
                    "m_nSetMethod",
                    &SetMethod::NAMES,
                    0,
                )?),
            },
            _ => return Ok(None),
        }))
    }

    /// The operators of a particle's end and bounds: its decays, clamps and spline ramps.
    fn read_end(class: &str, obj: &Obj<'_>) -> Result<Option<Self>> {
        Ok(Some(match class {
            "C_OP_RampScalarSpline" => Self::RampScalarSpline {
                rate: [obj.float("m_RateMin", 0.0)?, obj.float("m_RateMax", 0.0)?],
                start: [
                    obj.float("m_flStartTime_min", 0.0)?,
                    obj.float("m_flStartTime_max", 0.0)?,
                ],
                end: [
                    obj.float("m_flEndTime_min", 1.0)?,
                    obj.float("m_flEndTime_max", 1.0)?,
                ],
                bias: obj.float("m_flBias", 0.5)?,
                proportional: obj.bool("m_bProportionalOp", true)?,
                ease_out: obj.bool("m_bEaseOut", false)?,
                field: obj.field("m_nField", Field::RADIUS)?,
            },
            "C_OP_AlphaDecay" => Self::AlphaDecay {
                min_alpha: max_ordered(obj.float("m_flMinAlpha", 0.0)?, 0.0),
            },
            "C_OP_LerpEndCapScalar" => Self::LerpEndCapScalar {
                field: obj.field("m_nFieldOutput", Field::RADIUS)?,
                output: obj.float("m_flOutput", 1.0)?,
                lerp_time: obj.float("m_flLerpTime", 1.0)?,
            },
            "C_OP_ClampScalar" => Self::ClampScalar {
                field: obj.field("m_nFieldOutput", Field::RADIUS)?,
                min: FloatInput::read(obj, "m_flOutputMin", 0.0)?,
                max: FloatInput::read(obj, "m_flOutputMax", 1.0)?,
            },
            "C_OP_EndCapTimedDecay" => Self::EndCapTimedDecay {
                decay_time: FloatInput::read(obj, "m_flDecayTime", 0.0)?,
            },
            _ => return Ok(None),
        }))
    }

    /// The operators that follow a control point, the ground, the parent or the body.
    fn read_follow(class: &str, obj: &Obj<'_>) -> Result<Option<Self>> {
        Ok(Some(match class {
            "C_OP_DampenToCP" => Self::DampenToCp {
                control_point: obj.control_point("m_nControlPointNumber", 0)?,
                range: obj.float("m_flRange", 100.0)?,
                scale: obj.float("m_flScale", 1.0)?,
            },
            "C_OP_Orient2DRelToCP" => Self::Orient2dRelToCp {
                control_point: obj.control_point("m_nCP", 0)?,
                field: obj.field("m_nFieldOutput", Field::ROLL)?,
                offset_degrees: obj.float("m_flRotOffset", 0.0)?,
                spin_strength: obj.float("m_flSpinStrength", 1.0)?,
            },
            "C_OP_DistanceToCP" | "C_OP_DistanceToTransform" if !obj.bool("m_bLOS", false)? => {
                Self::DistanceToTransform(Box::new(distance_to_transform(obj)?))
            }
            "C_OP_MovementPlaceOnGround" => {
                Self::MovementPlaceOnGround(Box::new(ground_movement(obj)?))
            }
            "C_OP_InheritFromParentParticles" => Self::InheritFromParentParticles {
                scale: obj.float("m_flScale", 1.0)?,
                field: obj.field("m_nFieldOutput", Field::RADIUS)?,
                increment: obj.int_in("m_nIncrement", 1, -(1 << 16), 1 << 16)? as i32,
                random: obj.bool("m_bRandomDistribution", false)?,
            },
            "C_OP_MoveToHitbox" => move_to_hitbox(obj)?,
            _ => return Ok(None),
        }))
    }
}

fn cp_offset(obj: &Obj<'_>) -> Result<CpOffset> {
    Ok(CpOffset {
        start: obj.control_point("m_nStartCP", 0)?,
        end: obj.control_point("m_nEndCP", 1)?,
        input: obj.control_point("m_nInputCP", 3)?,
        origin: obj.control_point("m_nOffsetCP", 2)?,
        output: obj.control_point("m_nOuputCP", 4)?,
        input_range: [
            obj.float("m_flInputMin", 0.0)?,
            obj.float("m_flInputMax", 1.0)?,
        ],
        bias: obj.float("m_flInputBias", 0.5)?,
        radial: obj.bool("m_bRadialCheck", true)?,
        scale_offset: obj.bool("m_bScaleOffset", false)?,
        offset: obj.vec3("m_vecOffset", [0.0; 3])?,
    })
}

fn per_child(obj: &Obj<'_>) -> Result<Operator> {
    Ok(Operator::SetPerChildControlPoint {
        group: obj.int_in("m_nChildGroupID", 0, -1, 1 << 16)? as i32,
        control_point: obj.control_point("m_nFirstControlPoint", 0)?,
        count: obj.int_clamped("m_nNumControlPoints", 1, 0, 64)? as i32,
        first: FloatInput::read(obj, "m_nFirstSourcePoint", 0.0)?,
        increment: FloatInput::read(obj, "m_nParticleIncrement", 1.0)?,
        per_particle: obj.bool("m_bNumBasedOnParticleCount", false)?,
        orientation: obj.bool("m_bSetOrientation", false)?,
    })
}

fn fade_out(obj: &Obj<'_>) -> Result<Operator> {
    let (mut min, mut max) = (
        obj.float("m_flFadeOutTimeMin", 0.25)?,
        obj.float("m_flFadeOutTimeMax", 0.25)?,
    );
    // A random time from zero is an instant fade.
    if min != max && min == 0.0 {
        (min, max) = (f32::EPSILON, f32::EPSILON);
    }
    Ok(Operator::FadeOut {
        min,
        max,
        exponent: obj.float("m_flFadeOutTimeExp", 1.0)?,
        proportional: obj.bool("m_bProportional", true)?,
        ease: obj.bool("m_bEaseInAndOut", true)?,
    })
}

fn fade_and_kill(obj: &Obj<'_>) -> Result<Operator> {
    let mut start_in = obj.float("m_flStartFadeInTime", 0.0)?;
    let mut end_in = obj.float("m_flEndFadeInTime", 0.5)?;
    let mut start_out = obj.float("m_flStartFadeOutTime", 0.5)?;
    let mut end_out = obj.float("m_flEndFadeOutTime", 1.0)?;
    end_in = max_ordered(end_in, start_in);
    end_out = max_ordered(end_out, start_out);
    if start_in > start_out {
        (start_in, start_out) = (start_out, start_in);
    }
    if end_in > end_out {
        (end_in, end_out) = (end_out, end_in);
    }
    Ok(Operator::FadeAndKill {
        fade_in: [start_in, end_in],
        fade_out: [start_out, end_out],
        start_alpha: obj.float("m_flStartAlpha", 1.0)?,
        end_alpha: obj.float("m_flEndAlpha", 0.0)?,
    })
}

fn position_lock(obj: &Obj<'_>) -> Result<PositionLock> {
    // The exponents count in quarter steps.
    let quarter = |v: f32| (v.clamp(-255.0, 255.0) * 4.0).trunc() * 0.25;
    let threshold = obj.float("m_flJumpThreshold", 512.0)?;
    Ok(PositionLock {
        transform: Transform::read(obj, "m_nControlPointNumber", true)?,
        start: [
            obj.float("m_flStartTime_min", 1.0)?,
            obj.float("m_flStartTime_max", 1.0)?,
            quarter(obj.float("m_flStartTime_exp", 1.0)?),
        ],
        end: [
            obj.float("m_flEndTime_min", 1.0)?,
            obj.float("m_flEndTime_max", 1.0)?,
            quarter(obj.float("m_flEndTime_exp", 1.0)?),
        ],
        range: obj.float("m_flRange", 0.0)?,
        range_bias: FloatInput::read(obj, "m_flRangeBias", 0.2)?,
        jump_threshold: threshold,
        previous_scale: obj.float("m_flPrevPosScale", 1.0)?,
        lock_rotation: obj.bool("m_bLockRot", false)?,
        scale: VectorInput::read(obj, "m_vecScale", [1.0; 3])?,
        output: obj.field("m_nFieldOutput", Field::POSITION)?,
        output_previous: obj.field("m_nFieldOutputPrev", Field::POSITION_PREVIOUS)?,
    })
}

fn scalar_oscillation(obj: &Obj<'_>) -> Result<ScalarOscillation> {
    Ok(ScalarOscillation {
        field: obj.field("m_nField", Field::ALPHA)?,
        rate: [obj.float("m_RateMin", 0.0)?, obj.float("m_RateMax", 0.0)?],
        frequency: [
            obj.float("m_FrequencyMin", 1.0)?,
            obj.float("m_FrequencyMax", 1.0)?,
        ],
        multiplier: obj.float("m_flOscMult", 2.0)?,
        phase: obj.float("m_flOscAdd", 0.5)?,
        proportional: obj.bool("m_bProportional", true)?,
        proportional_window: obj.bool("m_bProportionalOp", true)?,
        start: [
            obj.float("m_flStartTime_min", 0.0)?,
            obj.float("m_flStartTime_max", 0.0)?,
        ],
        end: [
            obj.float("m_flEndTime_min", 1.0)?,
            obj.float("m_flEndTime_max", 1.0)?,
        ],
        fade_time: FadeTimeModifiers::read(obj)?,
    })
}

fn cp_to_scalar(obj: &Obj<'_>) -> Result<CpToScalar> {
    Ok(CpToScalar {
        control_point: obj.control_point("m_nCPInput", 0)?,
        component: VectorComponent::read(obj, "m_nField")?,
        field: obj.field("m_nFieldOutput", Field::RADIUS)?,
        input_range: [
            obj.float("m_flInputMin", 0.0)?,
            obj.float("m_flInputMax", 1.0)?,
        ],
        output_range: [
            obj.float("m_flOutputMin", 0.0)?,
            obj.float("m_flOutputMax", 1.0)?,
        ],
        time: [
            obj.float("m_flStartTime", -1.0)?,
            obj.float("m_flEndTime", -1.0)?,
        ],
        interpolation: obj.float("m_flInterpRate", 0.0)?,
        set_method: SetMethod::from_index(obj.choice("m_nSetMethod", &SetMethod::NAMES, 0)?),
    })
}

fn model_particle_points(obj: &Obj<'_>) -> Result<ModelParticleControlPoints> {
    let attachment_name = obj.str("m_AttachmentName")?.unwrap_or_default();
    let first_control_point = obj.control_point("m_nFirstControlPoint", 0)?;
    let count = obj.int_in(
        "m_nNumControlPoints",
        1,
        0,
        i64::from(MAX_CONTROL_POINT) + 1,
    )? as u8;
    let points = ModelParticleControlPoints {
        first_control_point,
        count: count.min((64 - first_control_point.index()) as u8),
        first_source: obj.int32("m_nFirstSourcePoint", 0)?,
        hitbox_set: set_name(obj)?,
        attachment_name: attachment_name.to_owned(),
        skin: obj.bool("m_bSkin", false)?,
        attachment: obj.bool("m_bAttachment", false)?,
    };
    points.validate()?;
    Ok(points)
}

impl ModelParticleControlPoints {
    pub(super) fn validate(&self) -> Result<()> {
        if self.count > MAX_CONTROL_POINT + 1 {
            return Err(malformed(WHAT, "too many model particle control points"));
        }
        if self.hitbox_set.len() > MAX_NAME || self.attachment_name.len() > MAX_NAME {
            return Err(malformed(
                WHAT,
                "a hitbox set or model attachment name is too long",
            ));
        }
        Ok(())
    }
}

fn oscillate(obj: &Obj<'_>) -> Result<Oscillate> {
    let field = obj.field("m_nField", Field::POSITION)?;
    Ok(Oscillate {
        field,
        rate_min: obj.vec3("m_RateMin", [0.0; 3])?,
        rate_max: obj.vec3("m_RateMax", [0.0; 3])?,
        frequency_min: obj.vec3("m_FrequencyMin", [1.0; 3])?,
        frequency_max: obj.vec3("m_FrequencyMax", [1.0; 3])?,
        multiplier: FloatInput::read(obj, "m_flOscMult", 2.0)?,
        offset: FloatInput::read(obj, "m_flOscAdd", 0.5)?,
        rate_scale: FloatInput::read(obj, "m_flRateScale", 1.0)?,
        proportional: obj.bool("m_bProportional", true)?,
        proportional_window: obj.bool("m_bProportionalOp", true)?,
        start: [
            obj.float("m_flStartTime_min", 0.0)?,
            obj.float("m_flStartTime_max", 0.0)?,
        ],
        end: [
            obj.float("m_flEndTime_min", 1.0)?,
            obj.float("m_flEndTime_max", 1.0)?,
        ],
        offset_position: obj.bool("m_bOffset", false)? && field == Field::POSITION,
    })
}

fn max_velocity(obj: &Obj<'_>) -> Result<Operator> {
    let mut max = FloatInput::read(obj, "m_flMaxVelocity", 0.0)?;
    // Before `vpcf66` a control point's component could stand in for the maximum.
    if obj.int("m_nOverrideCP", -1)? >= 0 {
        max = FloatInput::ControlPointComponent {
            control_point: obj.control_point("m_nOverrideCP", 0)?,
            component: obj.int_in("m_nOverrideCPField", 0, 0, 2)? as u8,
            mapping: super::input::Mapping::Direct,
        };
    }
    Ok(Operator::MaxVelocity {
        max,
        min: FloatInput::read(obj, "m_flMinVelocity", 0.0)?,
    })
}

fn percentage_between(class: &str, obj: &Obj<'_>) -> Result<PercentageBetween> {
    // Before `vpcf49` the ends were the control points `m_nStartCP` and `m_nEndCP` (1 by
    // default).
    let mut end = Transform::read_member(obj, "m_TransformEnd", "m_nEndCP", true)?;
    if class == "C_OP_PercentageBetweenCPs" && !obj.has("m_nEndCP") {
        end = Transform::point(ControlPoint::new(1).unwrap_or_default());
    }
    let alpha = matches!(
        obj.field("m_nFieldOutput", Field::RADIUS)?,
        Field::ALPHA | Field::ALPHA_ALTERNATE
    );
    let output = |key: &str, default: f32| -> Result<f32> {
        let value = obj.float(key, default)?;
        Ok(if alpha { value.clamp(0.0, 1.0) } else { value })
    };
    Ok(PercentageBetween {
        field: obj.field("m_nFieldOutput", Field::RADIUS)?,
        input: [
            obj.float("m_flInputMin", 0.0)?,
            obj.float("m_flInputMax", 1.0)?,
        ],
        output: [output("m_flOutputMin", 0.0)?, output("m_flOutputMax", 1.0)?],
        start: Transform::read_member(obj, "m_TransformStart", "m_nStartCP", true)?,
        end,
        set_method: SetMethod::from_index(obj.choice("m_nSetMethod", &SetMethod::NAMES, 0)?),
        active_range: obj.bool("m_bActiveRange", false)?,
        radial: obj.bool("m_bRadialCheck", true)?,
    })
}

fn distance_to_transform(obj: &Obj<'_>) -> Result<DistanceToTransform> {
    Ok(DistanceToTransform {
        field: obj.field("m_nFieldOutput", Field::RADIUS)?,
        input: [
            FloatInput::read(obj, "m_flInputMin", 0.0)?,
            FloatInput::read(obj, "m_flInputMax", 128.0)?,
        ],
        output: [
            FloatInput::read(obj, "m_flOutputMin", 0.0)?,
            FloatInput::read(obj, "m_flOutputMax", 1.0)?,
        ],
        // Before `vpcf49` the transform was the control point `m_nStartCP`.
        transform: Transform::read_member(obj, "m_TransformStart", "m_nStartCP", true)?,
        set_method: SetMethod::from_index(obj.choice("m_nSetMethod", &SetMethod::NAMES, 0)?),
        active_range: obj.bool("m_bActiveRange", false)?,
        additive: obj.bool("m_bAdditive", false)?,
        component_scale: VectorInput::read(obj, "m_vecComponentScale", [1.0; 3])?,
    })
}

fn ground_movement(obj: &Obj<'_>) -> Result<GroundMovement> {
    let point = |key: &str| -> Result<Option<ControlPoint>> {
        let index = obj.int_in(key, -1, -1, i64::from(MAX_CONTROL_POINT))?;
        Ok(u8::try_from(index).ok().and_then(ControlPoint::new))
    };
    Ok(GroundMovement {
        offset: FloatInput::read(obj, "m_flOffset", 0.0)?,
        max_trace_length: obj.float("m_flMaxTraceLength", 128.0)?,
        tolerance: obj.float("m_flTolerance", 32.0)?,
        direction: VectorInput::read(obj, "m_vecTraceDir", [0.0, 0.0, -1.0])?,
        trace_offset: obj.float("m_flTraceOffset", 64.0)?,
        lerp_rate: obj.float("m_flLerpRate", 0.0)?,
        references: [point("m_nRefCP1")?, point("m_nRefCP2")?],
        lerp_control_point: point("m_nLerpCP")?,
        miss: TraceMiss::read(obj)?,
        set_normal: obj.bool("m_bSetNormal", false)?,
        scale_offset: obj.bool("m_bScaleOffset", false)?,
        preserve_offset: point("m_nPreserveOffsetCP")?,
    })
}

fn move_to_hitbox(obj: &Obj<'_>) -> Result<Operator> {
    // Before `vpcf57` the model was the control point `m_nControlPointNumber`.
    let Some(control_point) = model_control_point(obj, "m_nControlPointNumber")? else {
        return Ok(Operator::Unsupported("C_OP_MoveToHitbox".to_owned()));
    };
    let types = ["HITBOX_LERP_LIFETIME", "HITBOX_LERP_CONSTANT"];
    Ok(Operator::MoveToHitbox {
        control_point,
        lifetime: [
            obj.float("m_flLifeTimeLerpStart", 0.0)?,
            obj.float("m_flLifeTimeLerpEnd", 1.0)?,
        ],
        previous_scale: obj.float("m_flPrevPosScale", 1.0)?,
        constant: obj.choice("m_nLerpType", &types, 0)? == 1,
        interpolation: FloatInput::read(obj, "m_flInterpolation", 1.0)?,
    })
}

fn from_particles(obj: &Obj<'_>) -> Result<ControlPointsFromParticles> {
    let first_control_point = obj.control_point("m_nFirstControlPoint", 0)?;
    let count = obj.int_clamped("m_nNumControlPoints", 1, 0, 64)?;
    Ok(ControlPointsFromParticles {
        group: obj.int_in("m_nChildGroupID", 0, -1, 1 << 16)? as i32,
        first_control_point,
        count: count.min(64 - first_control_point.index() as i64) as u8,
        first_source: FloatInput::read(obj, "m_nFirstSourcePoint", 0.0)?,
        reverse: obj.bool("m_bReverse", false)?,
        orientation: obj.bool("m_bSetOrientation", false)?,
    })
}

impl Force {
    pub(super) fn read(class: &str, obj: &Obj<'_>, behavior_version: i32) -> Result<Self> {
        Ok(match class {
            "C_OP_AttractToControlPoint" if !obj.bool("m_bApplyMinForce", false)? => {
                Self::AttractToControlPoint {
                    transform: Transform::read(
                        obj,
                        "m_nControlPointNumber",
                        obj.bool("m_bScaleLocal", false)?,
                    )?,
                    amount: FloatInput::read(obj, "m_fForceAmount", 100.0)?,
                    falloff: obj.float("m_fFalloffPower", 2.0)?,
                    min_distance: FloatInput::read(obj, "m_fMinimumDistance", 0.0)?,
                    component_scale: obj.vec3("m_vecComponentScale", [1.0; 3])?,
                }
            }
            "C_OP_CurlNoiseForce" => Self::CurlNoise(Box::new(CurlNoise::read(obj)?)),
            "C_OP_RandomForce" => Self::RandomForce {
                min: obj.vec3("m_MinForce", [0.0; 3])?,
                max: obj.vec3("m_MaxForce", [0.0; 3])?,
            },
            "C_OP_TwistAroundAxis" => {
                let control_point = obj.control_point("m_nControlPointNumber", 0)?;
                Self::TwistAroundAxis {
                    amount: obj.float("m_fForceAmount", 0.0)?,
                    axis: obj.vec3("m_TwistAxis", [0.0, 0.0, 1.0])?,
                    local: obj.bool("m_bLocalSpace", false)?,
                    control_point,
                    axis_control_point: if behavior_version >= 3 {
                        control_point
                    } else {
                        ControlPoint::default()
                    },
                }
            }
            other => Self::Unsupported(other.to_owned()),
        })
    }
}
