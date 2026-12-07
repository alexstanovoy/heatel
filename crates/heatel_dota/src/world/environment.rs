//! Dota 2 world environment metadata: regional lighting zones, sky/flow textures, weather colour
//! warps, reflection sky, and fog-of-war markers.

use heatel::kv3::Value;
use heatel::world::{EntityLump, LightAngles, WorldEnvironment};
use heatel::{Budget, Result, Source, Vpk};

use super::active_entity_lumps_in;
use super::light::{Lighting, default_zone, read_lighting};

/// Authored Dota 2 lighting and atmospheric resources from active entity lumps, extending
/// [`heatel::world::WorldEnvironment`].
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct DotaEnvironment {
    /// Generic Source 2 global light, distance fog, sky, and `color_correction` lookups.
    pub base: WorldEnvironment,
    /// Dota's default-weather day/night zones, including hemisphere shade, distance fog,
    /// and fog-of-war tint and darkness.
    pub lighting: Option<Lighting>,
    /// Angles, skies and map textures for each zone, in the same order as `lighting.zones`.
    pub zones: Vec<ZoneEnvironment>,
    /// Sky used for Dota reflections (`dota_reflection_skybox`), when authored.
    pub reflection_sky: Option<String>,
    /// Weather-specific Dota colour warps authored on `ent_dota_lightinfo` entities.
    pub color_warps: Vec<ColorWarpRef>,
    /// Dota fog-of-war bounds and map markers.
    pub fog_of_war: FogOfWar,
}

/// Source map lighting metadata beside one default-weather zone's shading values.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ZoneEnvironment {
    /// Day and night directions, in that order.
    pub sun_angles: [Option<LightAngles>; 2],
    /// Day and night directions, in that order.
    pub ambient_angles: [Option<LightAngles>; 2],
    /// Day and night directions, in that order.
    pub specular_angles: [Option<LightAngles>; 2],
    /// Day and night sky materials, in that order.
    pub sky_materials: [Option<String>; 2],
    /// Height-fog opacity texture.
    pub fog_opacity_map: Option<String>,
    /// Height-fog flow texture.
    pub fog_flow_map: Option<String>,
    /// World-space water flow texture.
    pub water_flow_map: Option<String>,
}

/// A Dota weather colour-warp texture authored on an `ent_dota_lightinfo` entity.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ColorWarpRef {
    /// Authored texture path (`color_warp_texture`).
    pub path: String,
    /// Name of the weather zone (`targetname`), when set.
    pub targetname: Option<String>,
    /// Blend-to-full weight (`color_warp_blend_to_full`), when set.
    pub weight: Option<f64>,
    /// `StartDisabled` flag, when authored.
    pub start_disabled: Option<bool>,
}

/// Authored fog-of-war map markers and extents.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct FogOfWar {
    /// Worldspawn fog grid extents `[min, max]` in Source units.
    pub bounds: Option<[[f64; 3]; 2]>,
    /// Named obstruction nodes (`ent_fow_blocker_node`), in active entity order.
    pub blockers: Vec<FogBlocker>,
    /// Sight sources (`ent_fow_revealer`), in active entity order.
    pub revealers: Vec<FogRevealer>,
}

/// A map-authored fog obstruction node (`ent_fow_blocker_node`).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct FogBlocker {
    /// World-space position in Source units.
    pub origin: [f64; 3],
    /// Name of the node (`targetname`).
    pub name: Option<String>,
    /// Name of the next node (`TargetNode`), when set.
    pub next: Option<String>,
}

/// A map-authored source of sight (`ent_fow_revealer`).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct FogRevealer {
    /// World-space position in Source units.
    pub origin: [f64; 3],
    /// Raw Source team number.
    pub team: Option<i64>,
    /// Vision range in Source units.
    pub range: Option<f64>,
}

impl DotaEnvironment {
    /// Reads Dota 2 environment metadata from the world's active entity lumps.
    pub fn read(src: &(impl Source + ?Sized), packages: &[&Vpk], world: &str) -> Result<Self> {
        let mut budget = Budget::named("dota world environment");
        let lumps = active_entity_lumps_in(src, packages, world, &mut budget)?;
        Self::from_lumps_in(&lumps, &mut budget)
    }

    /// Reads the Dota 2 environment from entity lumps already loaded by the caller.
    pub fn from_lumps(lumps: &[EntityLump]) -> Result<Self> {
        Self::from_lumps_in(lumps, &mut Budget::named("dota world environment"))
    }

    /// Like [`Self::from_lumps`], charging allocations to `budget`.
    pub fn from_lumps_in(lumps: &[EntityLump], budget: &mut Budget) -> Result<Self> {
        let base = WorldEnvironment::from_lumps(lumps)?;
        let entities = lumps.iter().flat_map(|lump| &lump.entities);
        let find = |class| {
            entities
                .clone()
                .find(|entity| str_field(entity, "classname") == Some(class))
        };
        let world = find("worldspawn");
        let mut result = Self {
            base,
            reflection_sky: path_in(
                find("dota_reflection_skybox").and_then(|e| text(e, "skyname")),
                budget,
            )?,
            ..Self::default()
        };
        if entities.clone().any(default_zone) {
            result.lighting = Some(read_lighting(entities.clone(), budget)?);
            for entity in entities.clone().filter(|entity| default_zone(entity)) {
                budget.charge_slots::<ZoneEnvironment>(1)?;
                result.zones.push(zone_environment(entity, budget)?);
            }
        }
        result.fog_of_war.bounds = world.and_then(|entity| {
            Some([
                vector(entity, "_dotatilegrid_fogbounds_min")?,
                vector(entity, "_dotatilegrid_fogbounds_max")?,
            ])
        });
        for entity in entities {
            if let Some(warp) = color_warp(entity, budget)? {
                budget.charge_slots::<ColorWarpRef>(1)?;
                result.color_warps.push(warp);
            }
            result.fog_of_war.read_marker(entity, budget)?;
        }
        Ok(result)
    }
}

impl FogOfWar {
    fn read_marker(&mut self, entity: &Value, budget: &mut Budget) -> Result<()> {
        match (str_field(entity, "classname"), vector(entity, "origin")) {
            (Some("ent_fow_blocker_node"), Some(origin)) => {
                budget.charge_slots::<FogBlocker>(1)?;
                self.blockers.push(FogBlocker {
                    origin,
                    name: copy_in(text(entity, "targetname"), budget)?,
                    next: copy_in(text(entity, "TargetNode"), budget)?,
                });
            }
            (Some("ent_fow_revealer"), Some(origin)) => {
                budget.charge_slots::<FogRevealer>(1)?;
                self.revealers.push(FogRevealer {
                    origin,
                    team: entity_int(entity, "teamnumber"),
                    range: scalar(entity, "visionrange"),
                });
            }
            _ => {}
        }
        Ok(())
    }
}

fn zone_environment(entity: &Value, budget: &mut Budget) -> Result<ZoneEnvironment> {
    let day_night = |day, night| [angles(entity, day), angles(entity, night)];
    let mut path = |key| path_in(text(entity, key), budget);
    Ok(ZoneEnvironment {
        sun_angles: day_night("light_direction_day", "light_direction_night"),
        ambient_angles: day_night("ambient_direction_day", "ambient_direction_night"),
        specular_angles: day_night("specular_direction_day", "specular_direction_night"),
        sky_materials: [path("skybox_material_day")?, path("skybox_material_night")?],
        fog_opacity_map: path("height_fog_textureOpacity")?,
        fog_flow_map: path("fog_flow_map_texture")?,
        water_flow_map: path("water_flow_map_texture")?,
    })
}

fn color_warp(entity: &Value, budget: &mut Budget) -> Result<Option<ColorWarpRef>> {
    if str_field(entity, "classname") != Some("ent_dota_lightinfo") {
        return Ok(None);
    }
    let Some(path) = path_in(text(entity, "color_warp_texture"), budget)? else {
        return Ok(None);
    };
    Ok(Some(ColorWarpRef {
        path,
        targetname: copy_in(text(entity, "targetname"), budget)?,
        weight: scalar(entity, "color_warp_blend_to_full"),
        start_disabled: boolean(entity, "StartDisabled")
            .or_else(|| boolean(entity, "startdisabled")),
    }))
}

pub(super) fn str_field<'a>(entity: &'a Value, key: &str) -> Option<&'a str> {
    entity.get(key).and_then(Value::as_str)
}

pub(super) fn text<'a>(entity: &'a Value, key: &str) -> Option<&'a str> {
    str_field(entity, key).filter(|text| !text.is_empty())
}

pub(super) fn copy_in(text: Option<&str>, budget: &mut Budget) -> Result<Option<String>> {
    text.map(|text| budget.copy_str(text)).transpose()
}

pub(super) fn path_in(text: Option<&str>, budget: &mut Budget) -> Result<Option<String>> {
    text.map(|path| {
        budget.charge_string(path.len())?;
        Ok(path.replace('\\', "/"))
    })
    .transpose()
}

pub(super) fn scalar(entity: &Value, key: &str) -> Option<f64> {
    match entity.get(key)?.unflagged() {
        Value::String(text) => text
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite()),
        value => value.finite_f64(),
    }
}

pub(super) fn vector(entity: &Value, key: &str) -> Option<[f64; 3]> {
    match entity.get(key)?.unflagged() {
        Value::String(text) => {
            let mut parts = text.split_ascii_whitespace();
            let mut result = [0.0; 3];
            for component in &mut result {
                *component = parts
                    .next()?
                    .parse::<f64>()
                    .ok()
                    .filter(|value| value.is_finite())?;
            }
            parts.next().is_none().then_some(result)
        }
        value => {
            let values = value.as_array()?;
            Some([
                values.first()?.finite_f64()?,
                values.get(1)?.finite_f64()?,
                values.get(2)?.finite_f64()?,
            ])
        }
    }
}

pub(super) fn boolean(entity: &Value, key: &str) -> Option<bool> {
    match entity.get(key)?.unflagged() {
        Value::String(text) => match text.trim() {
            "true" => Some(true),
            "false" => Some(false),
            _ => text.trim().parse::<i64>().ok().map(|n| n != 0),
        },
        value => value.as_bool().or_else(|| value.as_i64().map(|n| n != 0)),
    }
}

pub(super) fn entity_int(entity: &Value, key: &str) -> Option<i64> {
    match entity.get(key)?.unflagged() {
        Value::String(text) => text.trim().parse().ok(),
        other => other.as_i64(),
    }
}

fn angles(entity: &Value, key: &str) -> Option<LightAngles> {
    vector(entity, key).map(LightAngles)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_weather_color_warps_and_fog_of_war_markers() {
        let worldspawn = Value::object([
            ("classname", Value::from("worldspawn")),
            ("_dotatilegrid_fogbounds_min", Value::from("-8192 -8192 0")),
            ("_dotatilegrid_fogbounds_max", Value::from("8192 8192 0")),
        ]);
        let weather = Value::object([
            ("classname", Value::from("ent_dota_lightinfo")),
            ("targetname", Value::from("rain")),
            ("color_warp_texture", Value::from("materials\\grade.vtex")),
            ("color_warp_blend_to_full", Value::Float(0.25)),
        ]);
        let blocker = Value::object([
            ("classname", Value::from("ent_fow_blocker_node")),
            ("origin", Value::from("100 200 128")),
            ("targetname", Value::from("b0")),
            ("TargetNode", Value::from("b1")),
        ]);
        let revealer = Value::object([
            ("classname", Value::from("ent_fow_revealer")),
            ("origin", Value::from("-50 25 128")),
            ("teamnumber", Value::Int(2)),
            ("visionrange", Value::Float(800.0)),
        ]);
        let sky = Value::object([
            ("classname", Value::from("dota_reflection_skybox")),
            ("skyname", Value::from("materials\\sky\\reflect.vmat")),
        ]);
        let env = DotaEnvironment::from_lumps(&[EntityLump {
            entities: vec![worldspawn, weather, blocker, revealer, sky],
            children: Vec::new(),
        }])
        .unwrap();
        assert_eq!(
            env.reflection_sky.as_deref(),
            Some("materials/sky/reflect.vmat")
        );
        assert_eq!(env.color_warps.len(), 1);
        assert_eq!(env.color_warps[0].path, "materials/grade.vtex");
        assert_eq!(env.color_warps[0].targetname.as_deref(), Some("rain"));
        assert_eq!(env.color_warps[0].weight, Some(0.25));
        assert_eq!(
            env.fog_of_war.bounds,
            Some([[-8192.0, -8192.0, 0.0], [8192.0, 8192.0, 0.0]])
        );
        assert_eq!(env.fog_of_war.blockers.len(), 1);
        assert_eq!(env.fog_of_war.blockers[0].next.as_deref(), Some("b1"));
        assert_eq!(env.fog_of_war.revealers.len(), 1);
        assert_eq!(env.fog_of_war.revealers[0].team, Some(2));
        assert_eq!(env.fog_of_war.revealers[0].range, Some(800.0));
    }
}
