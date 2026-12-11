//! Dota 2 world entity keys, day/night lighting zones, fog-of-war markers, day/night world
//! particles, and terrain/water surface resolution.

mod environment;
mod light;
mod particles;
mod surface;

use std::sync::OnceLock;

use heatel::world::{
    EntityKeyTable, EntityLump, WorldDescriptors, WorldGeometry, active_entity_lumps_in_with_keys,
    active_entity_lumps_with_keys,
};
use heatel::{Budget, Resource, Result, Source, Vpk};

pub use environment::{
    ColorWarpRef, DotaEnvironment, FogBlocker, FogOfWar, FogRevealer, ZoneEnvironment,
};
pub use heatel::world::{Rgb, Shade};
pub use light::{Light, LightZone, Lighting, MAX_LIGHT_ZONES, ZoneShade, lighting, lighting_in};
pub use particles::{DotaWorldParticle, dota_particles, dota_particles_in};
pub use surface::{
    DotaSurfaces, TerrainLayer, TerrainMaterial, TerrainMeshRef, WaterMaterial, WaterSurfaceRef,
    resolve_surfaces,
};

/// Shaders whose materials blend multiple terrain layers or animate water in Dota 2 worlds; pass
/// to [`heatel::world::WorldOptions::layered_shaders`].
pub const DOTA_LAYERED_SHADERS: &[&str] = &["multiblend.vfx", "water_dota.vfx"];

/// Dota 2-specific binary entity key names beyond generic Source 2 keys.
pub const DOTA_ENTITY_KEYS: &[&str] = &[
    "_dotatilegrid_fogbounds_max",
    "_dotatilegrid_fogbounds_min",
    "AllowHeightFog",
    "ambient_color_day",
    "ambient_color_night",
    "ambient_direction_day",
    "ambient_direction_night",
    "ambient_scale_day",
    "ambient_scale_night",
    "color_day",
    "color_night",
    "color_warp_blend_to_full",
    "color_warp_texture",
    "dota_no_clouds",
    "fog_color_day",
    "fog_color_night",
    "fog_end_day",
    "fog_end_night",
    "fog_flow_map_texture",
    "fog_height_color_day",
    "fog_height_color_night",
    "fog_height_day",
    "fog_height_night",
    "fog_hight_color_day",
    "fog_hight_color_night",
    "fog_start_day",
    "fog_start_night",
    "fow_color_b_day",
    "fow_color_b_night",
    "fow_color_g_day",
    "fow_color_g_night",
    "fow_color_r_day",
    "fow_color_r_night",
    "fow_darkess_day",
    "fow_darkess_night",
    "fow_darkness_day",
    "fow_darkness_night",
    "height_fog_color_day",
    "height_fog_color_night",
    "height_fog_density_day",
    "height_fog_density_night",
    "height_fog_falloff",
    "height_fog_max_z",
    "height_fog_texture0",
    "height_fog_textureOpacity",
    "HeightFogAdjustment",
    "HeightFogDrawScale1",
    "HeightFogDrawScale2",
    "HeightFogMaskTexture",
    "HeightFogScale",
    "HeightFogScale1",
    "HeightFogScale2",
    "HeightFogScrollDir1",
    "HeightFogScrollDir2",
    "HeightFogTexture",
    "HeightFogWorldScale",
    "inner_radius",
    "light_direction_day",
    "light_direction_night",
    "light_scale_day",
    "light_scale_night",
    "no_reflection_fog",
    "outer_radius",
    "shadow_color_day",
    "shadow_color_night",
    "shadow_ground_scale_day",
    "shadow_ground_scale_night",
    "shadow_scale_day",
    "shadow_scale_night",
    "show_in_fog",
    "showatday",
    "showatnight",
    "skybox_material_day",
    "skybox_material_night",
    "skybox_tint_color_day",
    "skybox_tint_color_night",
    "specular_color_day",
    "specular_color_night",
    "specular_direction_day",
    "specular_direction_night",
    "visionrange",
    "water_flow_map_texture",
];

/// Returns the cached [`EntityKeyTable`] combining generic Source 2 keys with
/// [`DOTA_ENTITY_KEYS`].
pub fn dota_entity_keys() -> &'static EntityKeyTable {
    static TABLE: OnceLock<EntityKeyTable> = OnceLock::new();
    TABLE.get_or_init(|| EntityKeyTable::with_defaults(DOTA_ENTITY_KEYS))
}

/// Reads one binary or KV3 entity lump resolving both generic Source 2 keys and
/// [`DOTA_ENTITY_KEYS`].
pub fn read_entity_lump(resource: &Resource) -> Result<EntityLump> {
    EntityLump::read_with_keys(resource, dota_entity_keys())
}

/// Like [`read_entity_lump`], charging decoded data to `budget`.
pub fn read_entity_lump_in(resource: &Resource, budget: &mut Budget) -> Result<EntityLump> {
    EntityLump::read_in_with_keys(resource, dota_entity_keys(), budget)
}

/// Reads the startup-active entity lumps of a Dota 2 world, resolving binary entity keys with
/// [`dota_entity_keys`].
pub fn active_entity_lumps(
    src: &(impl Source + ?Sized),
    packages: &[&Vpk],
    path: &str,
) -> Result<Vec<EntityLump>> {
    active_entity_lumps_with_keys(src, packages, path, dota_entity_keys())
}

/// Like [`active_entity_lumps`], charging allocations to `budget`.
pub fn active_entity_lumps_in(
    src: &(impl Source + ?Sized),
    packages: &[&Vpk],
    path: &str,
    budget: &mut Budget,
) -> Result<Vec<EntityLump>> {
    active_entity_lumps_in_with_keys(src, packages, path, dota_entity_keys(), budget)
}

/// Full Dota 2 startup world descriptors: generic Source 2 placements paired with Dota lighting,
/// fog-of-war markers, terrain/water surfaces, and day/night particles.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct DotaWorldDescriptors {
    /// Generic Source 2 world geometry (nodes, static/aggregate/entity placements).
    pub geometry: WorldGeometry,
    /// Dota 2 lighting zones, sky/flow maps, colour warps, and fog-of-war markers.
    pub environment: DotaEnvironment,
    /// Resolved Dota 2 terrain (`multiblend`) and water (`water_dota`) surfaces.
    pub surfaces: DotaSurfaces,
    /// World particles (`dota_world_particle_system` and `info_particle_system`) with day/night
    /// and fog-of-war visibility flags.
    pub particles: Vec<DotaWorldParticle>,
}

impl DotaWorldDescriptors {
    /// Reads a Dota 2 world's active entity lumps, generic placements, Dota lighting/fog
    /// environment, multiblend/water surfaces, and particles.
    pub fn read(src: &(impl Source + ?Sized), packages: &[&Vpk], world: &str) -> Result<Self> {
        Self::read_in(
            src,
            packages,
            world,
            &mut Budget::named("dota world descriptors"),
        )
    }

    /// Like [`Self::read`], charging scene and descriptor storage to `budget`.
    pub fn read_in(
        src: &(impl Source + ?Sized),
        packages: &[&Vpk],
        path: &str,
        budget: &mut Budget,
    ) -> Result<Self> {
        let lumps = active_entity_lumps_in(src, packages, path, budget)?;
        let base = WorldDescriptors::from_world_and_lumps_in(src, packages, path, &lumps, budget)?;
        let environment = DotaEnvironment::from_lumps_in(&lumps, budget)?;
        let particles = dota_particles_in(&lumps, budget)?;
        let surfaces = resolve_surfaces(src, packages, &base.geometry, budget)?;
        Ok(Self {
            geometry: base.geometry,
            environment,
            surfaces,
            particles,
        })
    }
}
