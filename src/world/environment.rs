use super::{EntityLump, active_entity_lumps_in};
use crate::kv3::Value;
use crate::{Budget, Result, Source, Vpk};

/// A colour as Source writes it, each channel in `0..=255`.
pub type Rgb = [f64; 3];

/// A light colour and its intensity scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shade {
    /// Authored RGB colour in `0..=255`.
    pub color: Rgb,
    /// Authored intensity multiplier.
    pub scale: f64,
}

/// Authored lighting and atmospheric resources from the active entity lumps.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct WorldEnvironment {
    /// The global light controller (`env_global_light`), when present.
    pub global_light: Option<GlobalLight>,
    /// Global distance fog controller (`env_fog_controller`) values.
    pub fog: Option<DistanceFog>,
    /// Sky material or sky name from an `env_sky` entity or `worldspawn`.
    pub sky: Option<String>,
    /// Authored colour correction references (`color_correction` / `color_correction_volume`).
    pub color_grading: Vec<ColorGradingRef>,
}

/// A Source pitch, yaw and roll, in degrees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightAngles(pub [f64; 3]);

impl LightAngles {
    /// Unit direction of the rays in Source's Z-up frame. Pitch increases toward the ground.
    pub fn direction(self) -> [f64; 3] {
        let [pitch, yaw, _] = self.0.map(f64::to_radians);
        let (sin_pitch, cos_pitch) = pitch.sin_cos();
        let (sin_yaw, cos_yaw) = yaw.sin_cos();
        [cos_pitch * cos_yaw, cos_pitch * sin_yaw, -sin_pitch]
    }
}

/// Authored global light and hemisphere values.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct GlobalLight {
    /// Directional sun angles.
    pub sun_angles: Option<LightAngles>,
    /// Shadow angles when explicit, otherwise the global light's angles if shadows are enabled.
    pub shadow_angles: Option<LightAngles>,
    /// Whether the global light enables shadows.
    pub shadows_enabled: Option<bool>,
    /// Authored global sun colour and intensity.
    pub sun: Option<Shade>,
    /// Authored global hemisphere sky.
    pub sky: Option<Shade>,
    /// Authored global hemisphere ground/shadow lobe.
    pub ground: Option<Shade>,
    /// Authored colour of the secondary ambient lobe.
    pub secondary_ambient: Option<Rgb>,
    /// Orientation of the hemisphere.
    pub ambient_angles: Option<LightAngles>,
    /// Specular angles.
    pub specular_angles: Option<LightAngles>,
}

/// Primary colour and distances from an `env_fog_controller`.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct DistanceFog {
    /// Fog enable flag.
    pub enabled: Option<bool>,
    /// Start distance in Source units.
    pub start: Option<f64>,
    /// End distance in Source units.
    pub end: Option<f64>,
    /// RGB colour in 0..255.
    pub color: Option<Rgb>,
}

/// An entity's reference to a colour-grading lookup table.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ColorGradingRef {
    /// Authored asset path. Legacy colour correction can refer to an uncompiled `.raw` table.
    pub path: String,
    /// Class of the entity that names it.
    pub classname: String,
    /// Name of the entity, when set.
    pub targetname: Option<String>,
    /// Colour correction controller's maximum weight, when authored.
    pub weight: Option<f64>,
    /// Colour correction controller's `StartDisabled`, when authored.
    pub start_disabled: Option<bool>,
}

impl WorldEnvironment {
    /// Reads environment metadata from the world's active entity lumps.
    pub fn read(src: &(impl Source + ?Sized), packages: &[&Vpk], world: &str) -> Result<Self> {
        let mut budget = Budget::named("world environment");
        let lumps = active_entity_lumps_in(src, packages, world, &mut budget)?;
        Self::from_lumps_in(&lumps, &mut budget)
    }

    /// Reads the environment from entity lumps already selected by the caller.
    pub fn from_lumps(lumps: &[EntityLump]) -> Result<Self> {
        Self::from_lumps_in(lumps, &mut Budget::named("world environment"))
    }

    pub(super) fn from_lumps_in(lumps: &[EntityLump], budget: &mut Budget) -> Result<Self> {
        let entities = lumps.iter().flat_map(|lump| &lump.entities);
        let find = |class| {
            entities
                .clone()
                .find(|entity| entity.str_field("classname") == Some(class))
        };
        let world = find("worldspawn");
        let sky = find("env_sky")
            .and_then(|e| text(e, "skyname").or_else(|| text(e, "skyMaterial")))
            .or_else(|| world.and_then(|e| text(e, "skyname")));
        let mut result = Self {
            global_light: find("env_global_light").map(global_light),
            fog: find("env_fog_controller").map(distance_fog),
            sky: path_in(sky, budget)?,
            color_grading: Vec::new(),
        };
        for entity in entities {
            if let Some(reference) = color_grading(entity, budget)? {
                budget.slots::<ColorGradingRef>(1)?;
                result.color_grading.push(reference);
            }
        }
        Ok(result)
    }
}

fn global_light(entity: &Value) -> GlobalLight {
    let shade = |color, scale| {
        Some(Shade {
            color: vector(entity, color)?,
            scale: scalar(entity, scale)?,
        })
    };
    let sun_angles = angles(entity, "angles");
    let shadows_enabled = boolean(entity, "enableshadows");
    let shadow_angles = angles(entity, "shadowangles").or(if shadows_enabled == Some(true) {
        sun_angles
    } else {
        None
    });
    GlobalLight {
        sun_angles,
        shadow_angles,
        shadows_enabled,
        sun: shade("color", "lightscale"),
        sky: shade("ambientcolor1", "ambientscale1"),
        ground: shade("ambientcolor2", "ambientscale2"),
        secondary_ambient: vector(entity, "ambientcolor3"),
        ambient_angles: angles(entity, "ambientangles"),
        specular_angles: angles(entity, "specularangles"),
    }
}

fn distance_fog(entity: &Value) -> DistanceFog {
    DistanceFog {
        enabled: boolean(entity, "fogenable"),
        start: scalar(entity, "fogstart"),
        end: scalar(entity, "fogend"),
        color: vector(entity, "fogcolor"),
    }
}

fn color_grading(entity: &Value, budget: &mut Budget) -> Result<Option<ColorGradingRef>> {
    let class = entity.str_field("classname").unwrap_or_default();
    let (path, weight) = match class {
        "color_correction" | "color_correction_volume" => (
            text(entity, "filename").or_else(|| text(entity, "lookup_table")),
            scalar(entity, "maxweight"),
        ),
        _ => return Ok(None),
    };
    let Some(path) = path_in(path, budget)? else {
        return Ok(None);
    };
    Ok(Some(ColorGradingRef {
        path,
        classname: budget.copy(class)?,
        targetname: copy_in(text(entity, "targetname"), budget)?,
        weight,
        start_disabled: boolean(entity, "StartDisabled")
            .or_else(|| boolean(entity, "startdisabled")),
    }))
}

pub(super) fn text<'a>(entity: &'a Value, key: &str) -> Option<&'a str> {
    entity.str_field(key).filter(|text| !text.is_empty())
}

pub(super) fn copy_in(text: Option<&str>, budget: &mut Budget) -> Result<Option<String>> {
    text.map(|text| budget.copy(text)).transpose()
}

pub(super) fn path_in(text: Option<&str>, budget: &mut Budget) -> Result<Option<String>> {
    text.map(|path| {
        budget.string_of(path.len())?;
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

fn angles(entity: &Value, key: &str) -> Option<LightAngles> {
    vector(entity, key).map(LightAngles)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_lookup_paths_are_read_from_color_correction_entities() {
        let correction = Value::object([
            ("classname", Value::from("color_correction")),
            ("targetname", Value::from("sunset")),
            (
                "filename",
                Value::from("materials\\corrections\\sunset.raw"),
            ),
            ("maxweight", Value::from("0.6")),
            ("StartDisabled", Value::Bool(true)),
        ]);
        let volume = Value::object([
            ("classname", Value::from("color_correction_volume")),
            ("targetname", Value::from("cave")),
            ("lookup_table", Value::from("materials/grade.vtex")),
            ("maxweight", Value::Float(0.25)),
        ]);
        let environment = WorldEnvironment::from_lumps(&[EntityLump {
            entities: vec![correction, volume],
            children: Vec::new(),
        }])
        .unwrap();
        let [correction, volume] = environment.color_grading.as_slice() else {
            panic!("expected two authored lookups");
        };
        assert_eq!(correction.path, "materials/corrections/sunset.raw");
        assert_eq!(correction.weight, Some(0.6));
        assert_eq!(correction.start_disabled, Some(true));
        assert_eq!(volume.path, "materials/grade.vtex");
        assert_eq!(volume.targetname.as_deref(), Some("cave"));
    }
}
