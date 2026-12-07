use std::borrow::Cow;

use crate::budget::Budget;
use crate::error::Result;
use crate::sound::token;

// Common generic Source 2 entity properties, including worldspawn fields documented in the
// pinned ValveResourceFormat EntityLumpKnownKeys table. The binary encoding stores only their
// tokens, so names outside this vocabulary keep their numeric identity unless supplied via
// `EntityKeyTable`.
const NAMES: &[&str] = &[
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
    "data_cp",
    "data_cp_value",
    "detailmaterial",
    "detailvbsp",
    "effect_name",
    "enableshadows",
    "filename",
    "fogcolor",
    "fogenable",
    "fogend",
    "fogexponent",
    "foglerptime",
    "fogstart",
    "gametitle",
    "hammerid",
    "hammerUniqueId",
    "layerName",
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
    "parentname",
    "pvstype",
    "renderamt",
    "rendercolor",
    "renderfx",
    "rendermode",
    "scales",
    "shadowangles",
    "skin",
    "skyMaterial",
    "skyname",
    "solid",
    "spawnflags",
    "specularangles",
    "start_active",
    "startcolor",
    "startdark",
    "StartDisabled",
    "target",
    "targetname",
    "TargetNode",
    "teamnumber",
    "vrchaperone",
    "vrmovement",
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
