//! Renderers: how a system's particles are drawn.

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::error::{Result, malformed};

use super::input::{FloatInput, VectorInput};
use super::models::Models;
use super::read::{MAX_LAYERS, MAX_NAME, Obj, WHAT};

/// A renderer class.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub enum Renderer {
    /// `C_OP_RenderSprites`: a textured card per particle.
    Sprites(Box<Sprites>),
    /// `C_OP_RenderTrails`: a card per particle stretched back along its velocity.
    Trails(Box<Trails>),
    /// `C_OP_RenderRopes`: a ribbon through the particles in order.
    Ropes(Box<Ropes>),
    /// `C_OP_RenderProjected`: a decal per particle, projected onto what is below it.
    Projected(Box<Projected>),
    /// `C_OP_RenderDeferredLight`: a light per particle, of its colour, its radius' reach and
    /// its alpha's intensity.
    DeferredLight(Box<DeferredLight>),
    /// `C_OP_RenderModels`: a model per particle.
    Models(Box<Models>),
    /// `C_OP_RenderScreenVelocityRotate`: draws nothing; turns each particle's roll to the way
    /// it moved on the screen over its last step, for the renderers after it.
    ScreenVelocityRotate {
        /// Added to the roll, in degrees.
        forward_degrees: f32,
    },
    /// `C_OP_RenderStatusEffect`: model-wide material tint / color-warp / detail-2 overlay.
    StatusEffect(Box<StatusEffectRenderer>),
    /// A class this crate does not read.
    Unsupported(String),
}

/// How a renderer blends into what is behind (`ParticleOutputBlendMode_t`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub enum Blend {
    /// Over it, by alpha.
    #[default]
    Alpha,
    /// Added to it.
    Add,
    /// Added, and darkening by alpha.
    BlendAdd,
    /// Half each.
    HalfBlendAdd,
    /// Half added, half subtracted.
    NegHalfBlendAdd,
    /// Times twice the colour.
    Mod2x,
    /// The lighter of the two.
    Lighten,
}

/// Whether a renderer fades where it meets the scene's depth (`ParticleDepthFeatheringMode_t`).
///
/// The engine's default, the mode every renderer without the key has, is `Off`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub enum DepthFeathering {
    /// Hard-edged where it meets the scene.
    #[default]
    Off,
    /// Fades when the scene's depth is available (every desktop host has it).
    Optional,
    /// Fades, and asks the engine to keep the depth around for it.
    Required,
}

/// How a card faces (`ParticleOrientationChoiceList_t`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub enum Orientation {
    /// The camera.
    #[default]
    Screen,
    /// The camera, about the world's up axis.
    ScreenZ,
    /// Up, lying flat.
    WorldZ,
    /// Along the particle's normal.
    ParticleNormal,
    /// The camera, about the particle's normal.
    ScreenToNormal,
    /// The particle's own three rotations.
    Full,
}

/// How a texture layer gives a card its colour and alpha (Source's spritecard channel mix):
/// `A` is what the layers before it give (white and opaque before the first), `B` this layer's
/// texel; a luminance is Rec. 709's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub enum TextureChannels {
    /// Colour from `B`, alpha from `A`.
    Rgb,
    /// Colour and alpha from `B` (the usual).
    Rgba,
    /// Colour from `A`, alpha from `B`.
    A,
    /// Colour from `B`, alpha `A`'s times `B`'s.
    RgbA,
    /// `B`'s colour over `A`'s by `B`'s alpha, `A`'s alpha.
    RgbAlphaMask,
    /// `B`'s colour over `A`'s by `B`'s luminance, `A`'s alpha.
    RgbRgbMask,
    /// Colour from `B`, alpha `B`'s luminance.
    RgbaRgbAlpha,
    /// Colour from `A`, alpha `B`'s luminance.
    ARgbAlpha,
    /// Colour from `A`, alpha `A`'s times `B`'s luminance.
    RgbARgbAlpha,
    /// `B`'s red as colour, alpha from `A`.
    R,
    /// `B`'s green as colour, alpha from `A`.
    G,
    /// `B`'s blue as colour, alpha from `A`.
    B,
    /// `B`'s red as colour and alpha.
    RAlpha,
    /// `B`'s green as colour and alpha.
    GAlpha,
    /// `B`'s blue as colour and alpha.
    BAlpha,
}

/// How a texture layer after the first combines with what the ones before it give.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub enum LayerBlend {
    /// Their product.
    Multiply,
    /// Twice their product: 0.5 in the layer leaves it.
    Mod2x,
    /// The layer alone.
    Replace,
    /// Their sum.
    Add,
    /// The one before less the layer.
    Subtract,
    /// Their mean.
    Average,
    /// What is before scaled by the layer's luminance, with the layer's alpha.
    Luminance,
}

/// A texture layer after a renderer's first.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct TextureLayer {
    /// The texture (`materials/.../x.vtex`).
    pub texture: String,
    /// How it gives colour and alpha.
    pub channels: TextureChannels,
    /// How it combines with the layers before it.
    pub blend: LayerBlend,
    /// Its V scale and offset, then its U scale and offset.
    pub transform: [f32; 4],
}

const CHANNELS: [(&str, TextureChannels); 15] = [
    ("SPRITECARD_TEXTURE_CHANNEL_MIX_RGB", TextureChannels::Rgb),
    ("SPRITECARD_TEXTURE_CHANNEL_MIX_RGBA", TextureChannels::Rgba),
    ("SPRITECARD_TEXTURE_CHANNEL_MIX_A", TextureChannels::A),
    (
        "SPRITECARD_TEXTURE_CHANNEL_MIX_RGB_A",
        TextureChannels::RgbA,
    ),
    (
        "SPRITECARD_TEXTURE_CHANNEL_MIX_RGB_ALPHAMASK",
        TextureChannels::RgbAlphaMask,
    ),
    (
        "SPRITECARD_TEXTURE_CHANNEL_MIX_RGB_RGBMASK",
        TextureChannels::RgbRgbMask,
    ),
    (
        "SPRITECARD_TEXTURE_CHANNEL_MIX_RGBA_RGBALPHA",
        TextureChannels::RgbaRgbAlpha,
    ),
    (
        "SPRITECARD_TEXTURE_CHANNEL_MIX_A_RGBALPHA",
        TextureChannels::ARgbAlpha,
    ),
    (
        "SPRITECARD_TEXTURE_CHANNEL_MIX_RGB_A_RGBALPHA",
        TextureChannels::RgbARgbAlpha,
    ),
    ("SPRITECARD_TEXTURE_CHANNEL_MIX_R", TextureChannels::R),
    ("SPRITECARD_TEXTURE_CHANNEL_MIX_G", TextureChannels::G),
    ("SPRITECARD_TEXTURE_CHANNEL_MIX_B", TextureChannels::B),
    (
        "SPRITECARD_TEXTURE_CHANNEL_MIX_RALPHA",
        TextureChannels::RAlpha,
    ),
    (
        "SPRITECARD_TEXTURE_CHANNEL_MIX_GALPHA",
        TextureChannels::GAlpha,
    ),
    (
        "SPRITECARD_TEXTURE_CHANNEL_MIX_BALPHA",
        TextureChannels::BAlpha,
    ),
];

const LAYER_BLENDS: [(&str, LayerBlend); 7] = [
    ("SPRITECARD_TEXTURE_BLEND_MULTIPLY", LayerBlend::Multiply),
    ("SPRITECARD_TEXTURE_BLEND_MOD2X", LayerBlend::Mod2x),
    ("SPRITECARD_TEXTURE_BLEND_REPLACE", LayerBlend::Replace),
    ("SPRITECARD_TEXTURE_BLEND_ADD", LayerBlend::Add),
    ("SPRITECARD_TEXTURE_BLEND_SUBTRACT", LayerBlend::Subtract),
    ("SPRITECARD_TEXTURE_BLEND_AVERAGE", LayerBlend::Average),
    ("SPRITECARD_TEXTURE_BLEND_LUMINANCE", LayerBlend::Luminance),
];

/// What every renderer reads: its texture and how its colour reaches the screen.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Look {
    /// The texture (`materials/.../x.vtex`), the first layer's.
    pub texture: Option<String>,
    /// The texture's V scale and offset, then its U scale and offset.
    pub texture_transform: [f32; 4],
    /// How the first layer's texture gives colour and alpha.
    pub channels: TextureChannels,
    /// The texture layers after the first, in order.
    pub layers: Vec<TextureLayer>,
    /// The blend.
    pub blend: Blend,
    /// The colour's scale before blending.
    pub overbright: FloatInput,
    /// Extra colour over an alpha blend (the colour times 1 plus this).
    pub add_self: FloatInput,
    /// The colour clamped to 1 before blending.
    pub saturate: bool,
    /// The particles' colours are in gamma space.
    pub gamma_vertex_colors: bool,
    /// The alpha's scale.
    pub alpha_scale: FloatInput,
    /// The radius' scale.
    pub radius_scale: FloatInput,
    /// The colour's scale.
    pub color_scale: VectorInput,
    /// How the colour scale combines with the particle's colour.
    pub color_blend: ColorBlend,
    /// Drawn over everything, not hidden by what is in front.
    pub no_depth_test: bool,
    /// The sprite sheet's frames a second (or per lifetime, see `animate_in_fps`).
    pub animation_rate: f32,
    /// The rate is in frames a second rather than over the sequence a second.
    pub animate_in_fps: bool,
    /// Frames blend into the next one.
    pub blend_frames: bool,
    /// How the card faces.
    pub orientation: Orientation,
    /// The texture is a normal map that bends the view of what is behind (a heat haze), not a
    /// colour.
    pub refract: bool,
    /// World units the card is moved toward the camera when depth-tested (`m_flDepthBias`): what
    /// keeps a card lying on the ground from sinking into it.
    #[cfg_attr(feature = "serde", serde(default = "no_depth_bias"))]
    pub depth_bias: FloatInput,
    /// Whether the card fades into the scene where it meets it (`m_nFeatheringMode`).
    #[cfg_attr(feature = "serde", serde(default))]
    pub feathering: DepthFeathering,
    /// The distance from the scene's surface, along the view, at and below which a feathered card
    /// is gone (`m_flFeatheringMinDist`).
    #[cfg_attr(feature = "serde", serde(default = "feathering_min"))]
    pub feathering_min_distance: FloatInput,
    /// The distance from the scene's surface at and above which a feathered card is not faded
    /// (`m_flFeatheringMaxDist`).
    #[cfg_attr(feature = "serde", serde(default = "feathering_max"))]
    pub feathering_max_distance: FloatInput,
}

impl Look {
    pub(super) fn validate(&self) -> Result<()> {
        if self.layers.len() > MAX_LAYERS
            || self.texture.as_ref().is_some_and(|t| t.len() > MAX_NAME)
            || self.layers.iter().any(|l| l.texture.len() > MAX_NAME)
        {
            return Err(malformed(
                WHAT,
                "too many texture layers or too long a path",
            ));
        }
        let finite = self.texture_transform.iter().all(|v| v.is_finite())
            && self.animation_rate.is_finite()
            && self
                .layers
                .iter()
                .all(|l| l.transform.iter().all(|v| v.is_finite()));
        if !finite {
            return Err(malformed(WHAT, "a renderer look value that is no number"));
        }
        self.overbright.validate()?;
        self.add_self.validate()?;
        self.alpha_scale.validate()?;
        self.radius_scale.validate()?;
        self.color_scale.validate()?;
        self.depth_bias.validate()?;
        self.feathering_min_distance.validate()?;
        self.feathering_max_distance.validate()
    }
}

impl Renderer {
    pub(super) fn validate(&self) -> Result<()> {
        match self {
            Self::Sprites(s) => {
                s.look.validate()?;
                s.min_size.validate()?;
                s.max_size.validate()?;
                s.start_fade_size.validate()?;
                s.end_fade_size.validate()
            }
            Self::Trails(t) => {
                t.look.validate()?;
                let nums = [
                    t.max_length,
                    t.min_length,
                    t.length_scale,
                    t.length_fade_in,
                    t.radius_to_length,
                    t.forward_shift,
                ];
                if !nums.iter().all(|v| v.is_finite()) {
                    return Err(malformed(WHAT, "a trail renderer value that is no number"));
                }
                t.tail_alpha_scale.validate()?;
                t.tail_radius_scale.validate()?;
                t.head_radius_scale.validate()
            }
            Self::Ropes(r) => {
                r.look.validate()?;
                r.texture_v_world_size.validate()?;
                r.texture_v_scroll_rate.validate()?;
                r.texture_v_offset.validate()
            }
            Self::Projected(p) => {
                p.look.validate()?;
                if p.materials.len() > MAX_LAYERS || p.materials.iter().any(|m| m.len() > MAX_NAME)
                {
                    return Err(malformed(WHAT, "too many materials or too long a path"));
                }
                if let Some(depth) = p.projection_depth
                    && !depth.iter().all(|v| v.is_finite())
                {
                    return Err(malformed(WHAT, "a projection depth that is no number"));
                }
                p.material_selection.validate()
            }
            Self::DeferredLight(l) => {
                if l.texture.as_ref().is_some_and(|t| t.len() > MAX_NAME) {
                    return Err(malformed(WHAT, "too many materials or too long a path"));
                }
                if ![l.start_falloff, l.light_distance, l.spot_fov]
                    .iter()
                    .all(|v| v.is_finite())
                {
                    return Err(malformed(WHAT, "a light renderer value that is no number"));
                }
                l.radius_scale.validate()?;
                l.alpha_scale.validate()?;
                l.color_scale.validate()
            }
            Self::Models(m) => {
                if m.models.len() > super::models::MAX_MODELS
                    || m.models.iter().any(|(path, _)| path.len() > MAX_NAME)
                    || m.equipment_slot
                        .as_ref()
                        .is_some_and(|slot| slot.len() > MAX_NAME)
                    || m.override_material
                        .as_ref()
                        .is_some_and(|o| o.len() > MAX_NAME)
                {
                    return Err(malformed(WHAT, "too many materials or too long a path"));
                }
                Ok(())
            }
            Self::ScreenVelocityRotate { forward_degrees } => {
                if !forward_degrees.is_finite() {
                    return Err(malformed(WHAT, "a rotation that is no number"));
                }
                Ok(())
            }
            Self::StatusEffect(status) => {
                for tex in [
                    status.texture_color_warp.as_deref(),
                    status.texture_detail2.as_deref(),
                ]
                .into_iter()
                .flatten()
                {
                    if tex.len() > MAX_NAME {
                        return Err(malformed(WHAT, "a status effect texture path is too long"));
                    }
                }
                Ok(())
            }
            Self::Unsupported(_) => Ok(()),
        }
    }
}

#[cfg(feature = "serde")]
fn no_depth_bias() -> FloatInput {
    FloatInput::Literal(0.0)
}

/// The engine's default `m_flFeatheringMinDist`.
const FEATHERING_MIN_DISTANCE: f32 = 0.0;
/// The engine's default `m_flFeatheringMaxDist`, read from `CBaseRendererSource2`'s constructor.
const FEATHERING_MAX_DISTANCE: f32 = 15.0;

#[cfg(feature = "serde")]
fn feathering_min() -> FloatInput {
    FloatInput::Literal(FEATHERING_MIN_DISTANCE)
}

#[cfg(feature = "serde")]
fn feathering_max() -> FloatInput {
    FloatInput::Literal(FEATHERING_MAX_DISTANCE)
}

/// `C_OP_RenderSprites`' parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Sprites {
    /// The shared parameters.
    pub look: Look,
    /// The least radius, as a share of the distance to the camera.
    pub min_size: FloatInput,
    /// The largest, likewise.
    pub max_size: FloatInput,
    /// A card larger than this share of the distance starts to fade.
    pub start_fade_size: FloatInput,
    /// And is gone at this one.
    pub end_fade_size: FloatInput,
}

/// `C_OP_RenderTrails`' parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Trails {
    /// The shared parameters.
    pub look: Look,
    /// The longest trail.
    pub max_length: f32,
    /// The shortest.
    pub min_length: f32,
    /// The length's scale.
    pub length_scale: f32,
    /// The seconds a trail grows to its length over.
    pub length_fade_in: f32,
    /// The length ignores the step's duration.
    pub ignore_dt: bool,
    /// The radius at most this times the length.
    pub radius_to_length: f32,
    /// The tail's alpha scale.
    pub tail_alpha_scale: FloatInput,
    /// The tail's radius scale.
    pub tail_radius_scale: FloatInput,
    /// The head's radius scale.
    pub head_radius_scale: FloatInput,
    /// The head moved forward by this share of the length.
    pub forward_shift: f32,
}

/// `C_OP_RenderRopes`' parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Ropes {
    /// The shared parameters.
    pub look: Look,
    /// The least pieces per span.
    pub min_tessellation: u8,
    /// The most.
    pub max_tessellation: u8,
    /// World units one texture repeat covers along the rope.
    pub texture_v_world_size: FloatInput,
    /// World units a second the texture scrolls.
    pub texture_v_scroll_rate: FloatInput,
    /// World units the texture starts offset.
    pub texture_v_offset: FloatInput,
}

/// `C_OP_RenderProjected`'s parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Projected {
    /// The shared parameters; the materials, not these, name the texture and the blend.
    pub look: Look,
    /// The materials (`materials/.../x.vmat`) a particle picks one of.
    pub materials: Vec<String>,
    /// Which material, by index (clamped to the list).
    pub material_selection: FloatInput,
    /// The texture mirrored left to right.
    pub flip_horizontal: bool,
    /// The decal faces along the particle's normal rather than down.
    pub orient_to_normal: bool,
    /// How far below and above the particle the decal reaches, when set rather than its width.
    pub projection_depth: Option<[f32; 2]>,
}

/// `C_OP_RenderDeferredLight`'s parameters.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct DeferredLight {
    /// The reach's scale (the reach is the radius times it).
    pub radius_scale: FloatInput,
    /// The intensity's scale (the intensity is the alpha times it).
    pub alpha_scale: FloatInput,
    /// The colour's scale, combined with the particle's colour by `color_blend`.
    pub color_scale: VectorInput,
    /// How the colour scale combines with the particle's colour.
    pub color_blend: ColorBlend,
    /// The share of the reach past which the light starts to fade out.
    pub start_falloff: f32,
    /// A spot light's reach along the particle's normal (0: a point light).
    pub light_distance: f32,
    /// A spot light's field of view, in degrees.
    pub spot_fov: f32,
    /// The texture it names (`materials/.../x.vtex`), which a deferred light does not draw.
    pub texture: Option<String>,
}

/// How a renderer's colour scale combines with a particle's colour
/// (`ParticleColorBlendType_t`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub enum ColorBlend {
    /// The colour times the scale.
    #[default]
    Multiply,
    /// The colour times twice the scale.
    Multiply2x,
    /// The colour over the scale.
    Divide,
    /// The colour plus the scale.
    Add,
    /// The colour less the scale.
    Subtract,
    /// The colour times twice the scale (as `Multiply2x`).
    Mod2x,
    /// The colour screened by the scale.
    Screen,
    /// The larger of each channel.
    Max,
    /// The smaller of each channel.
    Min,
    /// The scale in place of the colour.
    Replace,
    /// The mean of the two.
    Average,
    /// The colour times the scale, inverted.
    Negate,
    /// The colour times the scale's luminance.
    Luminance,
}

const COLOR_BLENDS: [(&str, ColorBlend); 13] = [
    ("PARTICLE_COLOR_BLEND_MULTIPLY", ColorBlend::Multiply),
    ("PARTICLE_COLOR_BLEND_MULTIPLY2X", ColorBlend::Multiply2x),
    ("PARTICLE_COLOR_BLEND_DIVIDE", ColorBlend::Divide),
    ("PARTICLE_COLOR_BLEND_ADD", ColorBlend::Add),
    ("PARTICLE_COLOR_BLEND_SUBTRACT", ColorBlend::Subtract),
    ("PARTICLE_COLOR_BLEND_MOD2X", ColorBlend::Mod2x),
    ("PARTICLE_COLOR_BLEND_SCREEN", ColorBlend::Screen),
    ("PARTICLE_COLOR_BLEND_MAX", ColorBlend::Max),
    ("PARTICLE_COLOR_BLEND_MIN", ColorBlend::Min),
    ("PARTICLE_COLOR_BLEND_REPLACE", ColorBlend::Replace),
    ("PARTICLE_COLOR_BLEND_AVERAGE", ColorBlend::Average),
    ("PARTICLE_COLOR_BLEND_NEGATE", ColorBlend::Negate),
    ("PARTICLE_COLOR_BLEND_LUMINANCE", ColorBlend::Luminance),
];

/// The material a projected renderer has when its file names none.
const BASE_PROJECTED: &str = "materials/particle/base_projected.vmat";
/// The format that put a projected renderer's material into a list (`vpcf59`).
const PROJECTED_LIST: u32 = 59;

const BLENDS: [(&str, Blend); 7] = [
    ("PARTICLE_OUTPUT_BLEND_MODE_ALPHA", Blend::Alpha),
    ("PARTICLE_OUTPUT_BLEND_MODE_ADD", Blend::Add),
    ("PARTICLE_OUTPUT_BLEND_MODE_BLEND_ADD", Blend::BlendAdd),
    (
        "PARTICLE_OUTPUT_BLEND_MODE_HALF_BLEND_ADD",
        Blend::HalfBlendAdd,
    ),
    (
        "PARTICLE_OUTPUT_BLEND_MODE_NEG_HALF_BLEND_ADD",
        Blend::NegHalfBlendAdd,
    ),
    ("PARTICLE_OUTPUT_BLEND_MODE_MOD2X", Blend::Mod2x),
    ("PARTICLE_OUTPUT_BLEND_MODE_LIGHTEN", Blend::Lighten),
];

const FEATHERINGS: [(&str, DepthFeathering); 3] = [
    ("PARTICLE_DEPTH_FEATHERING_OFF", DepthFeathering::Off),
    (
        "PARTICLE_DEPTH_FEATHERING_ON_OPTIONAL",
        DepthFeathering::Optional,
    ),
    (
        "PARTICLE_DEPTH_FEATHERING_ON_REQUIRED",
        DepthFeathering::Required,
    ),
];

const ORIENTATIONS: [(&str, Orientation); 6] = [
    ("PARTICLE_ORIENTATION_SCREEN_ALIGNED", Orientation::Screen),
    (
        "PARTICLE_ORIENTATION_SCREEN_Z_ALIGNED",
        Orientation::ScreenZ,
    ),
    ("PARTICLE_ORIENTATION_WORLD_Z_ALIGNED", Orientation::WorldZ),
    (
        "PARTICLE_ORIENTATION_ALIGN_TO_PARTICLE_NORMAL",
        Orientation::ParticleNormal,
    ),
    (
        "PARTICLE_ORIENTATION_SCREENALIGN_TO_PARTICLE_NORMAL",
        Orientation::ScreenToNormal,
    ),
    (
        "PARTICLE_ORIENTATION_FULL_3AXIS_ROTATION",
        Orientation::Full,
    ),
];

impl Renderer {
    pub(super) fn read(class: &str, obj: &Obj<'_>, format: u32) -> Result<Self> {
        Ok(match class {
            "C_OP_RenderSprites" => Self::Sprites(Box::new(Sprites {
                look: Look::read(obj)?,
                min_size: FloatInput::read(obj, "m_flMinSize", 0.0)?,
                max_size: FloatInput::read(obj, "m_flMaxSize", 5000.0)?,
                start_fade_size: FloatInput::read(obj, "m_flStartFadeSize", 1e8)?,
                end_fade_size: FloatInput::read(obj, "m_flEndFadeSize", 2e8)?,
            })),
            "C_OP_RenderTrails" => Self::Trails(Box::new(Trails {
                look: Look::read(obj)?,
                max_length: obj.float("m_flMaxLength", 2000.0)?,
                min_length: obj.float("m_flMinLength", 0.0)?,
                length_scale: obj.float("m_flLengthScale", 1.0)?,
                length_fade_in: obj.float("m_flLengthFadeInTime", 0.0)?,
                ignore_dt: obj.bool("m_bIgnoreDT", false)?,
                radius_to_length: obj.float("m_flConstrainRadiusToLengthRatio", 1.0)?,
                tail_alpha_scale: FloatInput::read(obj, "m_flTailAlphaScale", 1.0)?,
                tail_radius_scale: FloatInput::read(obj, "m_flRadiusTaper", 1.0)?,
                head_radius_scale: FloatInput::read(obj, "m_flRadiusHeadTaper", 1.0)?,
                forward_shift: obj.float("m_flForwardShift", 0.0)?,
            })),
            "C_OP_RenderRopes" => Self::Ropes(Box::new(Ropes {
                look: Look::read(obj)?,
                min_tessellation: obj.int_clamped("m_nMinTesselation", 1, 0, 128)? as u8,
                max_tessellation: obj.int_clamped("m_nMaxTesselation", 128, 0, 128)? as u8,
                texture_v_world_size: FloatInput::read(obj, "m_flTextureVWorldSize", 10.0)?,
                texture_v_scroll_rate: FloatInput::read(obj, "m_flTextureVScrollRate", 0.0)?,
                texture_v_offset: FloatInput::read(obj, "m_flTextureVOffset", 0.0)?,
            })),
            "C_OP_RenderProjected" => Self::Projected(Box::new(projected(obj, format)?)),
            "C_OP_RenderDeferredLight" => Self::DeferredLight(Box::new(deferred_light(obj)?)),
            "C_OP_RenderModels" => Self::Models(Box::new(Models::read(obj, format)?)),
            "C_OP_RenderScreenVelocityRotate" => Self::ScreenVelocityRotate {
                forward_degrees: obj.float("m_flForwardDegrees", -90.0)?,
            },
            "C_OP_RenderStatusEffect" => Self::StatusEffect(Box::new(StatusEffectRenderer {
                texture_color_warp: obj
                    .bounded_str("m_pTextureColorWarp", "a status effect texture path")?
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                texture_detail2: obj
                    .bounded_str("m_pTextureDetail2", "a status effect texture path")?
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
            })),
            other => Self::Unsupported(other.to_owned()),
        })
    }

    /// The shared parameters of a renderer this crate reads.
    pub fn look(&self) -> Option<&Look> {
        match self {
            Self::Sprites(s) => Some(&s.look),
            Self::Trails(t) => Some(&t.look),
            Self::Ropes(r) => Some(&r.look),
            Self::Projected(p) => Some(&p.look),
            Self::DeferredLight(_)
            | Self::Models(_)
            | Self::ScreenVelocityRotate { .. }
            | Self::StatusEffect(_)
            | Self::Unsupported(_) => None,
        }
    }
}

/// `C_OP_RenderStatusEffect`'s texture bindings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct StatusEffectRenderer {
    /// 3D colour-warp LUT texture path (`m_pTextureColorWarp`).
    pub texture_color_warp: Option<String>,
    /// 2D detail-2 overlay texture path (`m_pTextureDetail2`).
    pub texture_detail2: Option<String>,
}

fn deferred_light(obj: &Obj<'_>) -> Result<DeferredLight> {
    let layers = obj.array("m_vecTexturesInput", MAX_LAYERS)?;
    let texture = match layers.first().map(Obj::new).transpose()? {
        Some(layer) => layer.bounded_str("m_hTexture", "a deferred light's texture path")?,
        None => obj.bounded_str("m_hTexture", "a deferred light's texture path")?,
    };
    Ok(DeferredLight {
        radius_scale: FloatInput::read(obj, "m_flRadiusScale", 1.0)?,
        alpha_scale: FloatInput::read(obj, "m_flAlphaScale", 1.0)?,
        color_scale: VectorInput::read(obj, "m_vecColorScale", [1.0; 3])?,
        color_blend: obj.choice_of("m_nColorBlendType", &COLOR_BLENDS, 0)?,
        start_falloff: obj.float("m_flStartFalloff", 0.25)?,
        light_distance: obj.float("m_flLightDistance", 0.0)?,
        spot_fov: obj.float("m_flSpotFoV", 60.0)?,
        texture: texture.map(str::to_owned),
    })
}

fn projected(obj: &Obj<'_>, format: u32) -> Result<Projected> {
    let mut materials = Vec::new();
    for entry in obj.array("m_vecProjectedMaterials", MAX_LAYERS)? {
        let path = Obj::new(entry)?.str("m_hMaterial")?.unwrap_or_default();
        materials.push(path.to_owned());
    }
    // Before `vpcf59` the one material was a member of its own, appended to the list.
    if format < PROJECTED_LIST && materials.len() < MAX_LAYERS {
        let path = obj.str("m_hProjectedMaterial")?.unwrap_or(BASE_PROJECTED);
        materials.push(path.to_owned());
    }
    if materials.iter().any(|m| m.len() > MAX_NAME) {
        return Err(malformed(WHAT, "a projected material's path is too long"));
    }
    let depth = obj
        .bool("m_bEnableProjectedDepthControls", false)?
        .then(|| {
            obj.float_pair(
                "m_flMinProjectionDepth",
                -128.0,
                "m_flMaxProjectionDepth",
                128.0,
            )
        })
        .transpose()?;
    Ok(Projected {
        look: Look::read(obj)?,
        materials,
        material_selection: FloatInput::read(obj, "m_flMaterialSelection", 0.0)?,
        flip_horizontal: obj.bool("m_bFlipHorizontal", false)?,
        orient_to_normal: obj.bool("m_bOrientToNormal", false)?,
        projection_depth: depth,
    })
}

/// A texture layer's V scale and offset, then its U scale and offset (`m_TextureControls`).
fn texture_transform(layer: Option<&Obj<'_>>) -> Result<[f32; 4]> {
    let controls = layer
        .map(|layer| layer.object("m_TextureControls"))
        .transpose()?
        .flatten();
    let control = |key: &str, default: f32| -> Result<f32> {
        let Some(controls) = &controls else {
            return Ok(default);
        };
        // Per-frame texture animation is not read: its literal value stands.
        Ok(match FloatInput::read(controls, key, default)? {
            FloatInput::Literal(value) => value,
            FloatInput::Unsupported { literal, .. } => literal,
            _ => default,
        })
    };
    Ok([
        control("m_flFinalTextureScaleV", 1.0)?,
        control("m_flFinalTextureOffsetV", 0.0)?,
        control("m_flFinalTextureScaleU", 1.0)?,
        control("m_flFinalTextureOffsetU", 0.0)?,
    ])
}

impl Look {
    fn read(obj: &Obj<'_>) -> Result<Self> {
        let entries = obj.array("m_vecTexturesInput", MAX_LAYERS)?;
        let mut entries = entries.iter().map(Obj::new);
        let first = entries.next().transpose()?;
        let texture = match &first {
            Some(layer) => layer.str("m_hTexture")?,
            None => obj.str("m_hTexture")?,
        };
        let mut layers = Vec::new();
        for layer in entries {
            let layer = layer?;
            let Some(texture) = layer.bounded_str("m_hTexture", "a texture layer's path")? else {
                continue;
            };
            layers.push(TextureLayer {
                texture: texture.to_owned(),
                channels: layer.choice_of("m_nTextureChannels", &CHANNELS, 1)?,
                blend: layer.choice_of("m_nTextureBlendMode", &LAYER_BLENDS, 0)?,
                transform: texture_transform(Some(&layer))?,
            });
        }
        Ok(Self {
            texture: texture.filter(|t| !t.is_empty()).map(str::to_owned),
            texture_transform: texture_transform(first.as_ref())?,
            channels: first.as_ref().map_or(Ok(TextureChannels::Rgba), |layer| {
                layer.choice_of("m_nTextureChannels", &CHANNELS, 1)
            })?,
            layers,
            blend: obj.choice_of("m_nOutputBlendMode", &BLENDS, 0)?,
            overbright: FloatInput::read(obj, "m_flOverbrightFactor", 1.0)?,
            add_self: FloatInput::read(obj, "m_flAddSelfAmount", 0.0)?,
            saturate: obj.bool("m_bSaturateColorPreAlphaBlend", true)?,
            gamma_vertex_colors: obj.bool("m_bGammaCorrectVertexColors", true)?,
            alpha_scale: FloatInput::read(obj, "m_flAlphaScale", 1.0)?,
            radius_scale: FloatInput::read(obj, "m_flRadiusScale", 1.0)?,
            color_scale: VectorInput::read(obj, "m_vecColorScale", [1.0; 3])?,
            color_blend: obj.choice_of("m_nColorBlendType", &COLOR_BLENDS, 0)?,
            no_depth_test: obj.bool("m_bDisableZBuffering", false)?,
            animation_rate: obj.float("m_flAnimationRate", 0.1)?,
            animate_in_fps: obj.bool("m_bAnimateInFPS", false)?,
            blend_frames: obj.bool("m_bBlendFramesSeq0", true)?,
            orientation: obj.choice_of("m_nOrientationType", &ORIENTATIONS, 0)?,
            refract: obj.bool("m_bRefract", false)?,
            depth_bias: FloatInput::read(obj, "m_flDepthBias", 0.0)?,
            feathering: obj.choice_of("m_nFeatheringMode", &FEATHERINGS, 0)?,
            feathering_min_distance: FloatInput::read(
                obj,
                "m_flFeatheringMinDist",
                FEATHERING_MIN_DISTANCE,
            )?,
            feathering_max_distance: FloatInput::read(
                obj,
                "m_flFeatheringMaxDist",
                FEATHERING_MAX_DISTANCE,
            )?,
        })
    }
}
