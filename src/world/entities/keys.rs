use std::borrow::Cow;

use crate::budget::Budget;
use crate::error::Result;
use crate::sound::token;

// Common entity properties, including worldspawn fields documented in the pinned
// ValveResourceFormat EntityLumpKnownKeys table. The binary encoding stores only their
// tokens, so names outside this vocabulary keep their numeric identity.
const NAMES: &[&str] = &[
    "_dotatilegrid_fogbounds_max",
    "_dotatilegrid_fogbounds_min",
    "AllowHeightFog",
    "ambient_color_day",
    "ambient_color_night",
    "ambient_direction_day",
    "ambient_direction_night",
    "ambient_scale_day",
    "ambient_scale_night",
    "ambientangles",
    "ambientcolor1",
    "ambientcolor2",
    "ambientcolor3",
    "ambientscale1",
    "ambientscale2",
    "angles",
    "backgroundMap",
    "baked_light_index_max",
    "baked_light_index_min",
    "classname",
    "coldworld",
    "color",
    "color_day",
    "color_night",
    "color_warp_blend_to_full",
    "color_warp_texture",
    "data_cp",
    "data_cp_value",
    "detailmaterial",
    "detailvbsp",
    "effect_name",
    "enableshadows",
    "filename",
    "fog_color_day",
    "fog_color_night",
    "fog_end_day",
    "fog_end_night",
    "fog_flow_map_texture",
    "fog_start_day",
    "fog_start_night",
    "fogcolor",
    "fogenable",
    "fogend",
    "fogexponent",
    "foglerptime",
    "fogstart",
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
    "gametitle",
    "hammerid",
    "hammerUniqueId",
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
    "layerName",
    "light_direction_day",
    "light_direction_night",
    "light_scale_day",
    "light_scale_night",
    "lightmap_queries",
    "lightscale",
    "lookup_table",
    "mapUsageType",
    "max_lightmap_resolution",
    "maxoccludeearea",
    "maxoccludeearea_x360",
    "maxpropscreenwidth",
    "maxweight",
    "minoccluderarea",
    "minoccluderarea_x360",
    "minpropscreenwidth",
    "model",
    "newunit",
    "origin",
    "outer_radius",
    "parentname",
    "pvstype",
    "renderamt",
    "rendercolor",
    "renderfx",
    "rendermode",
    "scales",
    "shadow_color_day",
    "shadow_color_night",
    "shadow_ground_scale_day",
    "shadow_ground_scale_night",
    "shadow_scale_day",
    "shadow_scale_night",
    "shadowangles",
    "show_in_fog",
    "showatday",
    "showatnight",
    "skin",
    "skyMaterial",
    "skybox_material_day",
    "skybox_material_night",
    "skybox_tint_color_day",
    "skybox_tint_color_night",
    "skyname",
    "solid",
    "spawnflags",
    "specular_color_day",
    "specular_color_night",
    "specular_direction_day",
    "specular_direction_night",
    "specularangles",
    "start_active",
    "startcolor",
    "startdark",
    "StartDisabled",
    "target",
    "targetname",
    "TargetNode",
    "teamnumber",
    "visionrange",
    "vrchaperone",
    "vrmovement",
    "water_flow_map_texture",
    "worldname",
];

static INDEX: [(u32, &str); NAMES.len()] = {
    let mut index = [(0, ""); NAMES.len()];
    let mut entry = 0;
    while entry < NAMES.len() {
        let hash = token(NAMES[entry]);
        let mut slot = entry;
        while slot > 0 && index[slot - 1].0 > hash {
            index[slot] = index[slot - 1];
            slot -= 1;
        }
        assert!(slot == 0 || index[slot - 1].0 != hash);
        index[slot] = (hash, NAMES[entry]);
        entry += 1;
    }
    index
};

/// Lookup table mapping Source 2 MurmurHash2 field tokens in binary entity lumps back to their
/// authored key names.
///
/// Construct once (for example in a [`std::sync::OnceLock`]) with [`Self::from_names`] or
/// [`Self::with_defaults`] and pass to [`EntityLump::read_with_keys`](super::EntityLump::read_with_keys)
/// or [`active_entity_lumps_with_keys`](crate::world::active_entity_lumps_with_keys).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntityKeyTable {
    entries: Vec<(u32, Cow<'static, str>)>,
}

impl Default for EntityKeyTable {
    /// The built-in generic Source 2 entity key table.
    fn default() -> Self {
        Self {
            entries: INDEX
                .iter()
                .map(|&(hash, name)| (hash, Cow::Borrowed(name)))
                .collect(),
        }
    }
}

impl EntityKeyTable {
    /// Builds a lookup table containing only the supplied key `names`.
    pub fn from_names(names: &[&str]) -> Self {
        let mut entries: Vec<(u32, Cow<'static, str>)> = names
            .iter()
            .map(|&name| (token(name), Cow::Owned(name.to_owned())))
            .collect();
        entries.sort_by_key(|&(hash, _)| hash);
        entries.dedup_by_key(|entry| entry.0);
        Self { entries }
    }

    /// Builds a lookup table combining this crate's built-in Source 2 entity keys with `extra`.
    pub fn with_defaults(extra: &[&str]) -> Self {
        let mut entries: Vec<(u32, Cow<'static, str>)> =
            Vec::with_capacity(INDEX.len() + extra.len());
        entries.extend(
            INDEX
                .iter()
                .map(|&(hash, name)| (hash, Cow::Borrowed(name))),
        );
        entries.extend(
            extra
                .iter()
                .map(|&name| (token(name), Cow::Owned(name.to_owned()))),
        );
        entries.sort_by_key(|&(hash, _)| hash);
        entries.dedup_by_key(|entry| entry.0);
        Self { entries }
    }

    /// Resolves a MurmurHash2 field token to its authored key name, when present in this table.
    pub fn resolve(&self, hash: u32) -> Option<&str> {
        self.entries
            .binary_search_by_key(&hash, |&(entry, _)| entry)
            .ok()
            .map(|index| self.entries[index].1.as_ref())
    }
}

pub(super) fn name(
    hash: u32,
    keys: Option<&EntityKeyTable>,
    budget: &mut Budget,
) -> Result<String> {
    let found = match keys {
        Some(table) => table.resolve(hash),
        None => INDEX
            .binary_search_by_key(&hash, |&(entry, _)| entry)
            .ok()
            .map(|index| INDEX[index].1),
    };
    match found {
        Some(name) => budget.copy(name),
        None => {
            budget.string_of("unknown_key_".len() + 8)?;
            Ok(format!("unknown_key_{hash:08x}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_key_table_resolves_added_names_and_defaults() {
        let custom = EntityKeyTable::from_names(&["custom_camera_fov", "custom_camera_near"]);
        assert_eq!(
            custom.resolve(token("custom_camera_fov")),
            Some("custom_camera_fov")
        );
        assert_eq!(custom.resolve(token("classname")), None);

        let merged = EntityKeyTable::with_defaults(&["custom_camera_fov", "classname"]);
        assert_eq!(
            merged.resolve(token("custom_camera_fov")),
            Some("custom_camera_fov")
        );
        assert_eq!(merged.resolve(token("classname")), Some("classname"));
    }
}
