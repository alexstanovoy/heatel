//! A map's world: its entity lumps, what they place, generic environment descriptors,
//! draw-call material resolution, and the world's geometry exported as glTF.

mod crop;
mod draws;
mod entities;
mod environment;
mod export;
mod geometry;
mod place;
mod placements;
mod scene;

pub use crop::DiagonalBand;
pub use draws::{ResolvedDrawMaterials, WorldDrawRef, resolve_draw_materials};
pub use entities::{EntityKeyTable, EntityLump};
pub use environment::{
    ColorGradingRef, DistanceFog, GlobalLight, LightAngles, Rgb, Shade, WorldEnvironment,
};
pub use export::{ExportedWorld, SkippedModel, WorldOptions, export_world};
pub use geometry::{
    PlacementSource, WorldDescriptors, WorldGeometry, WorldMaterialOverride, WorldNodeRef,
    WorldParticle, WorldPropPlacement,
};
pub use placements::{Placement, placements};
pub use scene::{
    MAX_ENTITY_LUMPS, active_entity_lumps, active_entity_lumps_in,
    active_entity_lumps_in_with_keys, active_entity_lumps_with_keys,
};
