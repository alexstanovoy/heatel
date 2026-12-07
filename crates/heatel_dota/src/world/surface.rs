//! Dota 2 terrain (`multiblend`) and water (`water_dota`) surface classification over
//! [`heatel::world::WorldGeometry`].

use heatel::material::{Material, shader_stem};
use heatel::world::{WorldDrawRef, WorldGeometry, resolve_draw_materials};
use heatel::{Budget, Error, Resource, Result, Source, Vpk, read_from};

use super::environment::path_in;
use crate::material::{DotaMaterialExt, GroundLayerLook, WaterLook};

/// Most transient bytes decoding one referenced material resource may take.
const MAX_MATERIAL_BYTES: usize = 64 << 20;

/// A terrain draw with an authored `multiblend` material.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct TerrainMeshRef {
    /// Where to find the geometry and its placement.
    pub draw: WorldDrawRef,
    /// Index in [`DotaSurfaces::terrain_materials`].
    pub material: usize,
}

/// A water draw with an authored `water_dota` material.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct WaterSurfaceRef {
    /// Where to find the geometry and its placement.
    pub draw: WorldDrawRef,
    /// Index in [`DotaSurfaces::water_materials`].
    pub material: usize,
}

/// One terrain material with four splat layers. Weights are in the model's vertex color attributes.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct TerrainMaterial {
    /// Full material path.
    pub path: String,
    /// Layers in shader slot and vertex colour channel order.
    pub layers: [TerrainLayer; 4],
    /// Primary tint masks, one layer per RGBA channel.
    pub tint_masks: Option<String>,
    /// Secondary tint masks, one layer per RGBA channel.
    pub secondary_tint_masks: Option<String>,
}

/// A terrain layer's shading and texture references.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct TerrainLayer {
    /// Authored tint, UV scale and rotation.
    pub look: GroundLayerLook,
    /// Layer colour texture. Alpha stores the reveal mask on layers 1 through 3.
    pub color: Option<String>,
    /// Layer's packed specular texture.
    pub specular: Option<String>,
}

/// Water shader parameters and texture bindings (`water_dota`).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct WaterMaterial {
    /// Full material path.
    pub path: String,
    /// Authored water shading parameters.
    pub look: WaterLook,
    /// Surface normals.
    pub normal: Option<String>,
    /// Flow lookup. The world may also name a world-space flow texture.
    pub flow: Option<String>,
    /// Noise texture.
    pub noise: Option<String>,
}

/// Resolved Dota 2 terrain and water draws and materials for a [`WorldGeometry`].
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct DotaSurfaces {
    /// Terrain draws using the Dota `multiblend` shader.
    pub terrain: Vec<TerrainMeshRef>,
    /// Water draws using the Dota `water_dota` shader.
    pub water: Vec<WaterSurfaceRef>,
    /// Terrain material table addressed by [`Self::terrain`].
    pub terrain_materials: Vec<TerrainMaterial>,
    /// Water material table addressed by [`Self::water`].
    pub water_materials: Vec<WaterMaterial>,
    /// Model or material paths that could not be resolved in the provided packages.
    pub missing_resources: Vec<String>,
}

#[derive(Clone, Copy)]
enum SurfaceKind {
    Other,
    Terrain(usize),
    Water(usize),
}

/// Resolves every draw call in `geometry` and classifies Dota `multiblend` terrain and
/// `water_dota` water surfaces.
pub fn resolve_surfaces(
    src: &(impl Source + ?Sized),
    packages: &[&Vpk],
    geometry: &WorldGeometry,
    budget: &mut Budget,
) -> Result<DotaSurfaces> {
    let resolved = resolve_draw_materials(src, packages, geometry, budget)?;
    let mut surfaces = DotaSurfaces {
        missing_resources: resolved.missing_models,
        ..DotaSurfaces::default()
    };
    let mut classified = Vec::with_capacity(resolved.materials.len());
    for path in &resolved.materials {
        let kind = classify_material(src, packages, path, &mut surfaces, budget)?;
        classified.push(kind);
    }
    for (draw, material_index) in resolved.draws {
        match classified[material_index] {
            SurfaceKind::Terrain(material) => {
                budget.charge_slots::<TerrainMeshRef>(1)?;
                surfaces.terrain.push(TerrainMeshRef { draw, material });
            }
            SurfaceKind::Water(material) => {
                budget.charge_slots::<WaterSurfaceRef>(1)?;
                surfaces.water.push(WaterSurfaceRef { draw, material });
            }
            SurfaceKind::Other => {}
        }
    }
    Ok(surfaces)
}

fn compiled(path: &str) -> String {
    if path.ends_with("_c") {
        path.to_owned()
    } else {
        format!("{path}_c")
    }
}

fn classify_material(
    src: &(impl Source + ?Sized),
    packages: &[&Vpk],
    path: &str,
    surfaces: &mut DotaSurfaces,
    budget: &mut Budget,
) -> Result<SurfaceKind> {
    let file = compiled(path);
    let bytes = match read_from(src, packages, &file) {
        Ok(bytes) => bytes,
        Err(Error::NotFound(_)) => {
            budget.charge_slots::<String>(1)?;
            budget.charge_string(file.len())?;
            surfaces.missing_resources.push(file);
            return Ok(SurfaceKind::Other);
        }
        Err(error) => return Err(error),
    };
    let resource = Resource::parse(&bytes)?;
    let mut scratch = Budget::with_limit("world material", MAX_MATERIAL_BYTES);
    let data = resource
        .data_in(&mut scratch)
        .ok_or_else(|| Error::malformed("world", format!("{file} has no DATA")))??;
    let shader = shader_stem(
        data.get("m_shaderName")
            .and_then(heatel::kv3::Value::as_str)
            .unwrap_or_default(),
    );
    if !matches!(shader, "multiblend" | "water_dota") {
        return Ok(SurfaceKind::Other);
    }
    let material = Material::from_vmat(path, &data)?;
    if let Some(look) = DotaMaterialExt::water_look(&material)? {
        let index = surfaces.water_materials.len();
        budget.charge_slots::<WaterMaterial>(1)?;
        surfaces
            .water_materials
            .push(water_material(&material, look, budget)?);
        return Ok(SurfaceKind::Water(index));
    }
    if let Some(looks) = DotaMaterialExt::ground_layers(&material)? {
        let index = surfaces.terrain_materials.len();
        budget.charge_slots::<TerrainMaterial>(1)?;
        surfaces
            .terrain_materials
            .push(terrain_material(&material, looks, budget)?);
        return Ok(SurfaceKind::Terrain(index));
    }
    Ok(SurfaceKind::Other)
}

fn texture(material: &Material, key: &str, budget: &mut Budget) -> Result<Option<String>> {
    let path = material
        .textures
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, path)| path.as_str())
        .filter(|path| !path.is_empty());
    path_in(path, budget)
}

fn water_material(
    material: &Material,
    look: WaterLook,
    budget: &mut Budget,
) -> Result<WaterMaterial> {
    Ok(WaterMaterial {
        path: budget.copy_str(&material.path)?,
        look,
        normal: texture(material, "g_tNormal", budget)?,
        flow: texture(material, "g_tFlow", budget)?,
        noise: texture(material, "g_tNoise", budget)?,
    })
}

fn terrain_material(
    material: &Material,
    looks: [GroundLayerLook; 4],
    budget: &mut Budget,
) -> Result<TerrainMaterial> {
    let mut layers = looks.map(|look| TerrainLayer {
        look,
        color: None,
        specular: None,
    });
    for (index, layer) in layers.iter_mut().enumerate() {
        layer.color = texture(material, &format!("g_tColor{index}"), budget)?;
        layer.specular = texture(material, &format!("g_tSpecular{index}"), budget)?;
    }
    Ok(TerrainMaterial {
        path: budget.copy_str(&material.path)?,
        layers,
        tint_masks: texture(material, "g_tTintMasks", budget)?,
        secondary_tint_masks: texture(material, "g_tTint2Masks", budget)?,
    })
}
