//! Dota 2 world particle emitters (`dota_world_particle_system` and `info_particle_system`) with
//! day/night and fog-of-war visibility flags.

use heatel::kv3::Value;
use heatel::world::EntityLump;
use heatel::{Budget, Result};

use super::environment::{boolean, entity_int, path_in, text, vector};

/// A Dota 2 map-authored particle spawn and its day/night and fog-of-war visibility flags.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct DotaWorldParticle {
    /// Effect resource path.
    pub effect: String,
    /// World position in Source units.
    pub origin: [f64; 3],
    /// Source pitch, yaw and roll in degrees.
    pub angles: [f64; 3],
    /// Whether it starts playing at map load.
    pub start_active: bool,
    /// Visibility during day and night, respectively (`showatday`, `showatnight`).
    pub day_night: [bool; 2],
    /// Visibility through fog of war (`show_in_fog`).
    pub show_in_fog: bool,
    /// Initial data control-point index and value, when authored.
    pub control_point: Option<(u32, [f64; 3])>,
}

/// Reads all `dota_world_particle_system` and `info_particle_system` entities from `lumps`.
pub fn dota_particles(lumps: &[EntityLump]) -> Result<Vec<DotaWorldParticle>> {
    dota_particles_in(lumps, &mut Budget::named("dota world particles"))
}

/// Like [`dota_particles`], charging allocations to `budget`.
pub fn dota_particles_in(
    lumps: &[EntityLump],
    budget: &mut Budget,
) -> Result<Vec<DotaWorldParticle>> {
    let mut out = Vec::new();
    for entity in lumps.iter().flat_map(|lump| &lump.entities) {
        if let Some(particle) = read_particle(entity, budget)? {
            budget.charge_slots::<DotaWorldParticle>(1)?;
            out.push(particle);
        }
    }
    Ok(out)
}

fn read_particle(row: &Value, budget: &mut Budget) -> Result<Option<DotaWorldParticle>> {
    if !matches!(
        row.get("classname").and_then(Value::as_str),
        Some("dota_world_particle_system" | "info_particle_system")
    ) {
        return Ok(None);
    }
    let Some(effect) = path_in(text(row, "effect_name"), budget)? else {
        return Ok(None);
    };
    let control_point = entity_int(row, "data_cp")
        .and_then(|index| Some((u32::try_from(index).ok()?, vector(row, "data_cp_value")?)));
    Ok(Some(DotaWorldParticle {
        effect,
        origin: vector(row, "origin").unwrap_or_default(),
        angles: vector(row, "angles").unwrap_or_default(),
        start_active: boolean(row, "start_active").unwrap_or(true),
        day_night: ["showatday", "showatnight"].map(|key| boolean(row, key).unwrap_or(true)),
        show_in_fog: boolean(row, "show_in_fog").unwrap_or(true),
        control_point,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dota_world_particle_day_night_and_fog_flags() {
        let lump = EntityLump {
            entities: vec![
                Value::object([
                    ("classname", Value::from("dota_world_particle_system")),
                    ("effect_name", Value::from("particles\\torch.vpcf")),
                    ("origin", Value::from("10 20 30")),
                    ("showatday", Value::from("0")),
                    ("showatnight", Value::from("1")),
                    ("show_in_fog", Value::Bool(false)),
                    ("data_cp", Value::Int(2)),
                    ("data_cp_value", Value::from("1 2 3")),
                ]),
                Value::object([
                    ("classname", Value::from("info_particle_system")),
                    ("effect_name", Value::from("particles/ambient.vpcf")),
                    ("start_active", Value::from("0")),
                ]),
            ],
            children: Vec::new(),
        };
        let particles = dota_particles(&[lump]).unwrap();
        assert_eq!(particles.len(), 2);
        assert_eq!(particles[0].effect, "particles/torch.vpcf");
        assert_eq!(particles[0].day_night, [false, true]);
        assert!(!particles[0].show_in_fog);
        assert_eq!(particles[0].control_point, Some((2, [1.0, 2.0, 3.0])));
        assert!(!particles[1].start_active);
        assert_eq!(particles[1].day_night, [true, true]);
        assert!(particles[1].show_in_fog);
    }
}
