//! Dota 2 shader-parameter extraction for water (`water_dota`), multi-layer terrain
//! (`multiblend` / `dota_terrain`), and hero (`hero` / `hero_fluid`) materials, plus Fresnel
//! lookup-table sampling.

use heatel::material::{Material, Source2Material, shader_stem};
use heatel::texture::Texture;
use heatel::{Error, Result};

/// Number of uniformly spaced samples along `u` in a Fresnel lookup table (`0, 1/16, ..., 1`).
pub const FRESNEL_LUT_POINTS: usize = 17;

/// Surface rendering parameters extracted from a `water_dota` material.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct WaterLook {
    /// Normal-map UV tiling scale.
    pub normal_uv_scale: f32,
    /// Flow cycle period in seconds.
    pub flow_interval: f32,
    /// Flow UV scroll distance per cycle.
    pub flow_scroll: f32,
    /// Flow noise UV scale.
    pub noise_uv_scale: f32,
    /// Flow noise strength.
    pub noise_strength: f32,
    /// Normal-map bump strength.
    pub bump_strength: f32,
    /// Screen-space refraction strength.
    pub refraction_amount: f32,
    /// RGB tint applied to refracted light.
    pub refraction_tint: [f32; 3],
    /// Reflection blend factor.
    pub reflection_amount: f32,
    /// Specular reflection exponent.
    pub reflection_power: f32,
    /// Reflection RGB colour.
    pub reflection_color: [f32; 3],
    /// Reflection direction vector.
    pub reflection_dir: [f32; 3],
    /// Fresnel reflectance factor.
    pub reflectance: f32,
    /// Depth scale in world units over which underwater fog saturates.
    pub depth: f32,
    /// Underwater fog RGB colour.
    pub fog_color: [f32; 3],
    /// Forced fog density range `[min, max]`.
    pub fog_override: [f32; 2],
    /// Default 2D flow vector when no flow-map texture is present.
    pub default_flow: [f32; 2],
    /// Fallback surface RGB colour for non-refraction paths.
    pub fallback_surface_color: [f32; 3],
    /// Fallback surface opacity.
    pub fallback_opacity: f32,
    /// Fallback surface lighting factor.
    pub fallback_surface_factor: f32,
    /// Fallback minimum surface brightness.
    pub fallback_min_color: f32,
    /// Fallback reflection RGB colour.
    pub fallback_reflection_color: [f32; 3],
    /// Fallback reflection exponent.
    pub fallback_reflection_power: f32,
    /// Fallback reflection direction vector.
    pub fallback_reflection_dir: [f32; 3],
    /// Fallback bump strength.
    pub fallback_bump_strength: f32,
}

/// Per-layer parameters extracted from a `multiblend` terrain material.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct GroundLayerLook {
    /// Primary layer RGB tint.
    pub tint_a: [f32; 3],
    /// Secondary layer RGB tint (selected by the layer's tint-mask channel).
    pub tint_b: [f32; 3],
    /// World-space UV tiling scale (`> 0.0`).
    pub scale: f32,
    /// UV rotation in degrees.
    pub rotation: f32,
}

/// Shading parameters extracted from a Dota `hero` character material.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct FigureLook {
    /// Rim highlight intensity scale.
    pub rim_scale: f32,
    /// Rim highlight RGB colour.
    pub rim_color: [f32; 3],
    /// Specular highlight exponent.
    pub spec_exp: f32,
    /// Specular highlight intensity scale.
    pub spec_scale: f32,
    /// Specular highlight RGB colour.
    pub spec_color: [f32; 3],
    /// Hemisphere ambient multiplier.
    pub ambient_scale: f32,
    /// Self-illumination RGB tint.
    pub glow_tint: [f32; 3],
    /// Self-illumination intensity scale.
    pub glow_scale: f32,
    /// Minimum floor values for mask channels: `[diffuse_warp, env_map, metalness, glow, spec,
    /// spec_exp]`.
    pub blend_full: [f32; 6],
}

/// Common inputs of the Dota hero shader. Each optional field represents an authored value.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct HeroShaderParams<'a> {
    /// Base color texture.
    pub color: Option<&'a str>,
    /// Normal map.
    pub normal: Option<&'a str>,
    /// First packed hero mask texture.
    pub masks1: Option<&'a str>,
    /// Second packed hero mask texture.
    pub masks2: Option<&'a str>,
    /// Diffuse response lookup texture.
    pub diffuse_warp: Option<&'a str>,
    /// Packed Fresnel warp texture. The hero shader reads rim, color and specular from RGB.
    pub fresnel_warp: Option<&'a str>,
    /// Separate color Fresnel texture, when authored.
    pub fresnel_warp_color: Option<&'a str>,
    /// Separate rim Fresnel texture, when authored.
    pub fresnel_warp_rim: Option<&'a str>,
    /// Three-dimensional Fresnel color lookup texture.
    pub fresnel_color_warp_3d: Option<&'a str>,
    /// Specular response lookup texture.
    pub specular_warp: Option<&'a str>,
    /// Environment reflection texture.
    pub cube_map: Option<&'a str>,
    /// Separate mask for environment reflections.
    pub cube_map_separate_mask: Option<&'a str>,
    /// First detail texture.
    pub detail: Option<&'a str>,
    /// Second detail texture.
    pub detail2: Option<&'a str>,
    /// Color tint mask texture.
    pub tint_mask: Option<&'a str>,
    /// Specular intensity.
    pub specular_scale: Option<f32>,
    /// Specular highlight exponent.
    pub specular_exponent: Option<f32>,
    /// Rim light intensity.
    pub rim_light_scale: Option<f32>,
    /// Authored `g_flSelfIllumScale`.
    pub self_illum_scale: Option<f32>,
    /// Authored `g_flIlluminationScale`.
    pub illumination_scale: Option<f32>,
    /// Authored scalar `g_flDetail1Scale`.
    pub detail1_scale: Option<f32>,
    /// First detail blend factor, including the `g_flDetailBlendFactor` spelling.
    pub detail1_blend_factor: Option<f32>,
    /// Specular light color.
    pub specular_color: Option<[f32; 4]>,
    /// Rim light color.
    pub rim_light_color: Option<[f32; 4]>,
    /// First detail UV scale vector.
    pub detail_tex_coord_scale: Option<[f32; 4]>,
    /// Whether alpha testing is enabled.
    pub alpha_test: Option<bool>,
    /// Whether translucent blending is enabled.
    pub translucent: Option<bool>,
    /// Whether shadow casting is suppressed.
    pub do_not_cast_shadows: Option<bool>,
    /// Whether specular lighting uses a cube map.
    pub specular_cube_map: Option<bool>,
    /// Whether metalness masks the cube map contribution.
    pub mask_cube_map_by_metalness: Option<bool>,
}

/// Common inputs of a four-layer Dota terrain shader (`multiblend` / `dota_terrain`).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct TerrainShaderParams<'a> {
    /// Layers 0 through 3 in index order.
    pub layers: [TerrainLayerParams<'a>; 4],
    /// First packed tint mask shared by the layers.
    pub tint_masks: Option<&'a str>,
    /// Second packed tint mask shared by the layers.
    pub tint2_masks: Option<&'a str>,
    /// Packed per-layer parallax mask.
    pub parallax_mask: Option<&'a str>,
    /// Whether the texture coordinates are in world space.
    pub worldspace_uvs: Option<bool>,
    /// Color tint applied across layers.
    pub global_tint: Option<[f32; 4]>,
}

/// Authored textures, UV controls and tints for one terrain layer.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct TerrainLayerParams<'a> {
    /// Base color texture.
    pub color: Option<&'a str>,
    /// Normal map.
    pub normal: Option<&'a str>,
    /// Packed specular texture for this layer.
    pub specular: Option<&'a str>,
    /// Layer UV scale.
    pub tex_coord_scale: Option<f32>,
    /// Layer UV rotation.
    pub tex_coord_rotation: Option<f32>,
    /// Layer UV offset.
    pub tex_coord_offset: Option<[f32; 4]>,
    /// Layer UV scrolling vector.
    pub tex_coord_scroll: Option<[f32; 4]>,
    /// Primary layer tint.
    pub tint: Option<[f32; 4]>,
    /// Secondary layer tint.
    pub tint_b: Option<[f32; 4]>,
    /// Third layer tint.
    pub tint_c: Option<[f32; 4]>,
    /// Fourth layer tint.
    pub tint_d: Option<[f32; 4]>,
}

/// Extension methods for extracting Dota 2 look parameters from [`heatel::material::Material`].
pub trait DotaMaterialExt {
    /// Extracts water rendering parameters when this material uses `water_dota`.
    ///
    /// # Errors
    ///
    /// Returns an error if any water parameter is non-finite.
    fn water_look(&self) -> Result<Option<WaterLook>>;

    /// Extracts the four terrain blend layers when this material uses `multiblend`.
    ///
    /// # Errors
    ///
    /// Returns an error if any layer parameter is non-finite or has a non-positive UV scale.
    fn ground_layers(&self) -> Result<Option<[GroundLayerLook; 4]>>;

    /// Extracts hero character shading parameters when this material uses `hero`.
    ///
    /// # Errors
    ///
    /// Returns an error if any shading parameter is non-finite.
    fn figure_look(&self) -> Result<Option<FigureLook>>;
}

impl DotaMaterialExt for Material {
    fn water_look(&self) -> Result<Option<WaterLook>> {
        WaterLook::from_material(self)
    }

    fn ground_layers(&self) -> Result<Option<[GroundLayerLook; 4]>> {
        GroundLayerLook::from_material(self)
    }

    fn figure_look(&self) -> Result<Option<FigureLook>> {
        FigureLook::from_material(self)
    }
}

/// Extension methods for reading Dota 2 hero and terrain shader views from
/// [`heatel::material::Source2Material`].
pub trait DotaSource2MaterialExt {
    /// Returns the hero inputs when the material uses a hero shader (`hero` or `hero_fluid`).
    fn hero_params(&self) -> Option<HeroShaderParams<'_>>;

    /// Returns the indexed layers when the material uses a terrain shader
    /// (`multiblend` or `dota_terrain`).
    fn terrain_params(&self) -> Option<TerrainShaderParams<'_>>;
}

impl DotaSource2MaterialExt for Source2Material {
    fn hero_params(&self) -> Option<HeroShaderParams<'_>> {
        hero_params(self)
    }

    fn terrain_params(&self) -> Option<TerrainShaderParams<'_>> {
        terrain_params(self)
    }
}

/// Returns the hero inputs when `material` uses `hero` or `hero_fluid`.
pub fn hero_params(material: &Source2Material) -> Option<HeroShaderParams<'_>> {
    if !matches!(shader_stem(material.shader_name()), "hero" | "hero_fluid") {
        return None;
    }
    Some(HeroShaderParams {
        color: material.texture("g_tColor"),
        normal: material.texture("g_tNormal"),
        masks1: material.texture("g_tMasks1"),
        masks2: material.texture("g_tMasks2"),
        diffuse_warp: material.texture("g_tDiffuseWarp"),
        fresnel_warp: material.texture("g_tFresnelWarp"),
        fresnel_warp_color: material.texture("g_tFresnelWarpColor"),
        fresnel_warp_rim: material.texture("g_tFresnelWarpRim"),
        fresnel_color_warp_3d: material.texture("g_tFresnelColorWarp3D"),
        specular_warp: material.texture("g_tSpecularWarp"),
        cube_map: material.texture("g_tCubeMap"),
        cube_map_separate_mask: material.texture("g_tCubeMapSeparateMask"),
        detail: material.texture("g_tDetail"),
        detail2: material.texture("g_tDetail2"),
        tint_mask: material.texture("g_tTintMask"),
        specular_scale: material.scalar("g_flSpecularScale"),
        specular_exponent: material.scalar("g_flSpecularExponent"),
        rim_light_scale: material.scalar("g_flRimLightScale"),
        self_illum_scale: material.scalar("g_flSelfIllumScale"),
        illumination_scale: material.scalar("g_flIlluminationScale"),
        detail1_scale: material.scalar("g_flDetail1Scale"),
        detail1_blend_factor: material
            .scalar("g_flDetail1BlendFactor")
            .or_else(|| material.scalar("g_flDetailBlendFactor")),
        specular_color: material.vector("g_vSpecularColor"),
        rim_light_color: material.vector("g_vRimLightColor"),
        detail_tex_coord_scale: material.vector("g_vDetailTexCoordScale"),
        alpha_test: material.flag("F_ALPHA_TEST"),
        translucent: material.flag("F_TRANSLUCENT"),
        do_not_cast_shadows: material.flag("F_DO_NOT_CAST_SHADOWS"),
        specular_cube_map: material.flag("F_SPECULAR_CUBE_MAP"),
        mask_cube_map_by_metalness: material.flag("F_MASK_CUBE_MAP_BY_METALNESS"),
    })
}

/// Returns the indexed layers when `material` uses `multiblend` or `dota_terrain`.
pub fn terrain_params(material: &Source2Material) -> Option<TerrainShaderParams<'_>> {
    if !matches!(
        shader_stem(material.shader_name()),
        "multiblend" | "dota_terrain"
    ) {
        return None;
    }
    Some(TerrainShaderParams {
        layers: std::array::from_fn(|index| terrain_layer(material, index)),
        tint_masks: material.texture("g_tTintMasks"),
        tint2_masks: material.texture("g_tTint2Masks"),
        parallax_mask: material.texture("g_tParallaxMask"),
        worldspace_uvs: material.flag("F_WORLDSPACE_UVS"),
        global_tint: material.vector("g_vGlobalTint"),
    })
}

fn terrain_layer(material: &Source2Material, index: usize) -> TerrainLayerParams<'_> {
    TerrainLayerParams {
        color: material.texture(&format!("g_tColor{index}")),
        normal: material.texture(&format!("g_tNormal{index}")),
        specular: material.texture(&format!("g_tSpecular{index}")),
        tex_coord_scale: material.scalar(&format!("g_flTexCoordScale{index}")),
        tex_coord_rotation: material.scalar(&format!("g_flTexCoordRotate{index}")),
        tex_coord_offset: material.vector(&format!("g_vTexCoordOffset{index}")),
        tex_coord_scroll: material.vector(&format!("g_vTexCoordScroll{index}")),
        tint: material.vector(&format!("g_vColorTint{index}")),
        tint_b: material.vector(&format!("g_vColorTintB{index}")),
        tint_c: material.vector(&format!("g_vColorTintC{index}")),
        tint_d: material.vector(&format!("g_vColorTintD{index}")),
    }
}

impl WaterLook {
    /// Extracts water rendering parameters from `material`, returning `Ok(None)` for non-water
    /// materials.
    pub fn from_material(material: &Material) -> Result<Option<Self>> {
        if shader_stem(&material.shader) != "water_dota" {
            return Ok(None);
        }
        let f = |key: &str, default: f32, label: &str| {
            finite_float(material, key, default, "water look", label)
        };
        let v3 = |key: &str, default: [f32; 3], label: &str| {
            finite_vec(material, key, default, "water look", label)
        };
        let v2 = |key: &str, default: [f32; 2], label: &str| {
            finite_vec(material, key, default, "water look", label)
        };
        Ok(Some(Self {
            normal_uv_scale: f("g_flNormalUvScale", 500.0, "normal uv scale")?,
            flow_interval: f("g_flNormalFlowTimeIntervalInSeconds", 0.6, "flow interval")?,
            flow_scroll: f("g_flNormalFlowUvScrollDistance", 0.18, "flow scroll")?,
            noise_uv_scale: f("g_flNoiseUvScale", 0.0005, "noise uv scale")?,
            noise_strength: f("g_flNoiseStrength", 2.0, "noise strength")?,
            bump_strength: f("g_flBumpStrength", 1.0, "bump strength")?,
            refraction_amount: f("g_flRefractionAmount", 0.06, "refraction amount")?,
            refraction_tint: v3("g_vRefractionTint", [1.0; 3], "refraction tint")?,
            reflection_amount: f("g_flReflectionAmount", 0.2, "reflection amount")?,
            reflection_power: f("g_flReflectionPower", 2.403, "reflection power")?,
            reflection_color: v3("g_vReflectionColor", [1.0; 3], "reflection colour")?,
            reflection_dir: v3("g_vReflectionDir", [0.0, -1.0, 0.0], "reflection direction")?,
            reflectance: f("g_flReflectance", 0.33, "reflectance")?,
            depth: f("g_flWaterDepth", 35.0, "water depth")?,
            fog_color: v3("g_vWaterFogColor", [0.0; 3], "fog colour")?,
            fog_override: [
                f("g_flForceFogOverrideMin", 0.0, "fog override min")?,
                f("g_flForceFogOverrideMax", 0.0, "fog override max")?,
            ],
            default_flow: v2("TextureFlow", [0.0, 0.0], "default flow")?,
            fallback_surface_color: v3(
                "g_vLowEndSurfaceColor",
                [0.184, 0.275, 0.243],
                "fallback surface colour",
            )?,
            fallback_opacity: f("g_flLowEndSurfaceOpacity", 0.875, "fallback opacity")?,
            fallback_surface_factor: f(
                "g_flLowEndSurfaceFactor",
                0.224,
                "fallback surface factor",
            )?,
            fallback_min_color: f(
                "g_flLowEndSurfaceMinimumColor",
                0.104,
                "fallback minimum colour",
            )?,
            fallback_reflection_color: v3(
                "g_vLowEndReflectionColor",
                [0.729; 3],
                "fallback reflection colour",
            )?,
            fallback_reflection_power: f(
                "g_flLowEndReflectionPower",
                2.247,
                "fallback reflection power",
            )?,
            fallback_reflection_dir: v3(
                "g_vLowEndReflectionDir",
                [-0.03, -1.0, 0.273],
                "fallback reflection direction",
            )?,
            fallback_bump_strength: f("g_flLowEndBumpStrength", 0.15, "fallback bump strength")?,
        }))
    }
}

impl GroundLayerLook {
    /// Extracts the four terrain blend layers from `material`, returning `Ok(None)` for
    /// non-terrain materials.
    pub fn from_material(material: &Material) -> Result<Option<[Self; 4]>> {
        if shader_stem(&material.shader) != "multiblend" {
            return Ok(None);
        }
        let mut layers = [Self {
            tint_a: [1.0; 3],
            tint_b: [1.0; 3],
            scale: 1.0,
            rotation: 0.0,
        }; 4];
        for (i, slot) in layers.iter_mut().enumerate() {
            let v3 =
                |key: &str, label: &str| finite_vec(material, key, [1.0; 3], "ground layer", label);
            let f = |key: &str, default: f32, label: &str| {
                finite_float(material, key, default, "ground layer", label)
            };
            let tint_a = v3(
                &format!("g_vColorTint{i}"),
                &format!("layer {i} primary tint"),
            )?;
            let tint_b = v3(
                &format!("g_vColorTintB{i}"),
                &format!("layer {i} secondary tint"),
            )?;
            let scale = f(
                &format!("g_flTexCoordScale{i}"),
                1.0,
                &format!("layer {i} scale"),
            )?;
            if scale <= 0.0 {
                return Err(Error::malformed(
                    "ground layer",
                    format!("layer {i} scale must be positive"),
                ));
            }
            *slot = Self {
                tint_a,
                tint_b,
                scale,
                rotation: f(
                    &format!("g_flTexCoordRotate{i}"),
                    0.0,
                    &format!("layer {i} rotation"),
                )?,
            };
        }
        Ok(Some(layers))
    }
}

impl FigureLook {
    /// Extracts character shading parameters from `material`, returning `Ok(None)` for
    /// non-character materials.
    pub fn from_material(material: &Material) -> Result<Option<Self>> {
        if shader_stem(&material.shader) != "hero" {
            return Ok(None);
        }
        let f = |key: &str, default: f32, label: &str| {
            finite_float(material, key, default, "figure look", label)
        };
        let v3 = |key: &str, default: [f32; 3], label: &str| {
            finite_vec(material, key, default, "figure look", label)
        };
        Ok(Some(Self {
            rim_scale: f("g_flRimLightScale", 1.0, "rim scale")?,
            rim_color: v3("g_vRimLightColor", [1.0; 3], "rim colour")?,
            spec_exp: f("g_flSpecularExponent", 32.0, "specular exponent")?,
            spec_scale: f("g_flSpecularScale", 1.0, "specular scale")?,
            spec_color: v3("g_vSpecularColor", [1.0; 3], "specular colour")?,
            ambient_scale: f("g_flAmbientScale", 1.0, "ambient scale")?,
            glow_tint: v3("g_vSelfIllumTint", [1.0; 3], "glow tint")?,
            glow_scale: f("g_flSelfIllumScale", 1.0, "glow scale")?,
            blend_full: [
                f("g_flDiffuseWarpBlendToFull", 0.0, "diffuse warp floor")?,
                f("g_flEnvMapBlendToFull", 0.0, "env map floor")?,
                f("g_flMetalnessBlendToFull", 0.0, "metalness floor")?,
                f("g_flSelfIllumBlendToFull", 0.0, "glow floor")?,
                f("g_flSpecularBlendToFull", 0.0, "specular floor")?,
                f(
                    "g_flSpecularExponentBlendToFull",
                    0.0,
                    "specular exponent floor",
                )?,
            ],
        }))
    }
}

/// Samples a 2D Fresnel lookup texture along its middle row (`v = 0.5`) at [`FRESNEL_LUT_POINTS`]
/// evenly spaced `u` positions (`0, 1/16, ..., 15/16, 1`), returning `[rim, color, spec]` RGB
/// bytes per sample.
///
/// # Errors
///
/// Returns an error if the texture is empty or cannot be decoded to RGBA8.
pub fn sample_fresnel_lut(texture: &Texture) -> Result<[[u8; 3]; FRESNEL_LUT_POINTS]> {
    let width = texture.width() as usize;
    let height = texture.height() as usize;
    if width == 0 || height == 0 {
        return Err(Error::malformed("fresnel lut", "empty texture"));
    }
    let rgba = texture.to_rgba8()?;
    let row = height / 2;
    let last = FRESNEL_LUT_POINTS - 1;
    let mut table = [[0u8; 3]; FRESNEL_LUT_POINTS];
    for (i, entry) in table.iter_mut().enumerate() {
        let x = if i == last {
            width - 1
        } else {
            i * width / last
        };
        let offset = (row * width + x) * 4;
        let pixel = rgba
            .get(offset..offset + 3)
            .ok_or_else(|| Error::malformed("fresnel lut", "pixel index out of bounds"))?;
        *entry = [pixel[0], pixel[1], pixel[2]];
    }
    Ok(table)
}

fn finite_float(
    material: &Material,
    key: &str,
    default: f32,
    what: &'static str,
    label: &str,
) -> Result<f32> {
    match material.float(key) {
        Some(v) if v.is_finite() => Ok(v),
        Some(_) => Err(Error::malformed(what, format!("non-finite {label}"))),
        None => Ok(default),
    }
}

fn finite_vec<const N: usize>(
    material: &Material,
    key: &str,
    default: [f32; N],
    what: &'static str,
    label: &str,
) -> Result<[f32; N]> {
    match material.vector(key) {
        Some(v) if v[..N].iter().all(|c| c.is_finite()) => Ok(std::array::from_fn(|i| v[i])),
        Some(_) => Err(Error::malformed(what, format!("non-finite {label}"))),
        None => Ok(default),
    }
}

#[cfg(test)]
mod tests {
    use heatel::kv3::Value;
    use heatel::material::MaterialParameter;

    use super::*;

    fn named(name: &str, field: &str, value: impl Into<Value>) -> Value {
        Value::object([("m_name", Value::from(name)), (field, value.into())])
    }

    #[test]
    fn ground_layer_reports_invalid_tint_before_invalid_scale() {
        let mut material = Material::from_vmat(
            "ground.vmat",
            &Value::object([("m_shaderName", "multiblend.vfx")]),
        )
        .unwrap();
        material
            .vectors
            .push(("g_vColorTint0".to_owned(), [f32::NAN; 4]));
        material.floats.push(("g_flTexCoordScale0".to_owned(), 0.0));
        let error = material.ground_layers().unwrap_err();
        assert_eq!(
            error.to_string(),
            "ground layer: non-finite layer 0 primary tint"
        );
    }

    #[test]
    fn hero_water_and_ground_looks_reject_non_finite_parameters() {
        let mut hero = Material::from_vmat(
            "hero_test.vmat",
            &Value::object([("m_shaderName", "hero.vfx")]),
        )
        .unwrap();
        hero.floats.extend([
            ("g_flRimLightScale".into(), 10.0),
            ("g_flSpecularExponent".into(), 24.0),
            ("g_flSpecularScale".into(), 5.0),
            ("g_flAmbientScale".into(), 1.25),
            ("g_flSelfIllumScale".into(), 2.0),
            ("g_flMetalnessBlendToFull".into(), 0.5),
        ]);
        hero.vectors.extend([
            ("g_vRimLightColor".into(), [0.5, 0.75, 1.0, 0.0]),
            ("g_vSpecularColor".into(), [0.8, 0.9, 1.0, 0.0]),
            ("g_vSelfIllumTint".into(), [1.0, 0.25, 0.0, 0.0]),
        ]);
        let look = hero.figure_look().unwrap().expect("figure look");
        assert_eq!(look.rim_scale, 10.0);
        assert_eq!(look.rim_color, [0.5, 0.75, 1.0]);
        assert_eq!(look.spec_exp, 24.0);
        assert_eq!(look.spec_scale, 5.0);
        assert_eq!(look.glow_scale, 2.0);
        assert_eq!(look.blend_full, [0.0, 0.0, 0.5, 0.0, 0.0, 0.0]);
        hero.floats[0].1 = f32::NAN;
        assert!(hero.figure_look().is_err());

        let mut water = Material::from_vmat(
            "river.vmat",
            &Value::object([("m_shaderName", "water_dota.vfx")]),
        )
        .unwrap();
        water.floats.push(("g_flWaterDepth".into(), 35.0));
        water
            .vectors
            .push(("g_vRefractionTint".into(), [0.35, 0.66, 0.78, 0.0]));
        assert_eq!(water.water_look().unwrap().unwrap().depth, 35.0);
        water.floats[0].1 = f32::INFINITY;
        assert!(water.water_look().is_err());

        let mut ground = Material::from_vmat(
            "terrain.vmat",
            &Value::object([("m_shaderName", "multiblend.vfx")]),
        )
        .unwrap();
        ground.floats.push(("g_flTexCoordScale1".into(), 3.0));
        ground.floats.push(("g_flTexCoordRotate1".into(), 7.0));
        let layers = ground.ground_layers().unwrap().unwrap();
        assert_eq!(layers[1].scale, 3.0);
        assert_eq!(layers[1].rotation, 7.0);
        ground.floats.push(("g_flTexCoordScale0".into(), 0.0));
        assert!(ground.ground_layers().is_err());
    }

    #[test]
    fn hero_slots_preserve_authored_values_and_numeric_storage() {
        let material = Source2Material::from_vmat(Value::object([
            ("m_shaderName", Value::from("hero.vfx")),
            ("m_materialName", Value::from("materials/test/hero.vmat")),
            (
                "m_textureParams",
                Value::from_array([
                    named("g_tFresnelWarp", "m_pValue", "fresnel.vtex"),
                    named("g_tFresnelWarpRim", "m_pValue", "rim.vtex"),
                    named("custom_slot", "m_pValue", "custom.vtex"),
                ]),
            ),
            (
                "m_intParams",
                Value::from_array([
                    named("g_flSpecularScale", "m_nValue", 2),
                    named("F_ALPHA_TEST", "m_nValue", 0),
                ]),
            ),
            (
                "m_dynamicParams",
                Value::from_array([named("g_flRimLightScale", "m_value", Value::blob([1]))]),
            ),
        ]))
        .unwrap();

        let hero = material.hero_params().unwrap();
        assert_eq!(material.shader_name(), "hero.vfx");
        assert_eq!(material.material_name(), Some("materials/test/hero.vmat"));
        assert_eq!(hero.specular_scale, Some(2.0));
        assert_eq!(hero.fresnel_warp, Some("fresnel.vtex"));
        assert_eq!(hero.fresnel_warp_rim, Some("rim.vtex"));
        assert_eq!(hero.normal, None);
        assert_eq!(material.flag("F_ALPHA_TEST"), Some(false));
        assert_eq!(material.flag("F_TRANSLUCENT"), None);
        assert_eq!(material.texture("custom_slot"), Some("custom.vtex"));
        assert!(material.parameters().any(|field| matches!(
            field,
            ("g_flRimLightScale", MaterialParameter::Dynamic([1]))
        )));
    }

    #[test]
    fn terrain_keeps_layer_indices_and_last_value_of_duplicate_keys() {
        let material = Source2Material::from_vmat(Value::object([
            ("m_shaderName", Value::from("dota_terrain")),
            (
                "m_textureParams",
                Value::from_array([
                    named("g_tColor3", "m_pValue", "first.vtex"),
                    named("g_tColor3", "m_pValue", "last.vtex"),
                    named("g_tNormal2", "m_pValue", "normal.vtex"),
                ]),
            ),
            (
                "m_vectorParams",
                Value::from_array([named("g_vColorTintB3", "m_value", [1, 2, 3, 4])]),
            ),
        ]))
        .unwrap();

        let terrain = material.terrain_params().unwrap();
        assert_eq!(terrain.layers[3].color, Some("last.vtex"));
        assert_eq!(terrain.layers[2].normal, Some("normal.vtex"));
        assert_eq!(terrain.layers[0].color, None);
        assert_eq!(terrain.layers[3].tint_b, Some([1.0, 2.0, 3.0, 4.0]));
    }
}
