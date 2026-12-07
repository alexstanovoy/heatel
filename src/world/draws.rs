//! Generic draw-call material resolution over placed Source 2 models, applying placement skins
//! and per-mesh/per-draw material overrides.

use std::collections::HashMap;

use super::geometry::{WorldGeometry, WorldPropPlacement};
use super::scene::{
    MAX_WORLD_MODEL_BYTES, MAX_WORLD_READ_BYTES, charge_world_read, compiled, skin_material,
};
use crate::error::malformed;
use crate::{Budget, Error, Model, Result, Source, Vpk};

/// A draw call's address in a placed Source 2 model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorldDrawRef {
    /// Index in the world's placement list.
    pub placement: usize,
    /// Index in the model's mesh list.
    pub mesh: usize,
    /// Index in that mesh's draw calls.
    pub draw_call: usize,
}

/// Effective draw-call material bindings resolved across all model placements in a
/// [`WorldGeometry`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ResolvedDrawMaterials {
    /// Unique material paths referenced by resolved draws, in first-seen order.
    pub materials: Vec<String>,
    /// `(draw, material_index)` pairs indexing into [`Self::materials`], in placement/mesh/draw
    /// order.
    pub draws: Vec<(WorldDrawRef, usize)>,
    /// Compiled model paths (`.vmdl_c`) that could not be found in the provided packages.
    pub missing_models: Vec<String>,
}

impl ResolvedDrawMaterials {
    /// Iterates every resolved `(draw, material_path)` pair in placement order.
    pub fn iter(&self) -> impl Iterator<Item = (WorldDrawRef, &str)> {
        self.draws
            .iter()
            .map(|&(draw, index)| (draw, self.materials[index].as_str()))
    }
}

/// Resolves every placed model's draw calls in `geometry` to its effective material path,
/// applying placement skins and per-mesh/per-draw material overrides.
pub fn resolve_draw_materials(
    src: &(impl Source + ?Sized),
    packages: &[&Vpk],
    geometry: &WorldGeometry,
    budget: &mut Budget,
) -> Result<ResolvedDrawMaterials> {
    let mut reader = Reader {
        src,
        packages,
        budget,
        bytes_read: 0,
    };
    let mut models = HashMap::new();
    let mut material_index: HashMap<String, usize> = HashMap::new();
    let mut resolved = ResolvedDrawMaterials::default();
    for (index, placement) in geometry.placements.iter().enumerate() {
        if !models.contains_key(placement.model.as_str()) {
            reader.budget.slots::<(&str, Option<ModelDraws>)>(1)?;
            let model = reader.model_missing(&placement.model, &mut resolved.missing_models)?;
            models.insert(placement.model.as_str(), model);
        }
        let Some(model) = &models[placement.model.as_str()] else {
            continue;
        };
        reader.budget.slots::<((usize, usize), &str)>(
            placement.material_overrides.len().saturating_mul(2),
        )?;
        model.visit(placement, index, |draw, path| {
            if path.is_empty() {
                return Ok(());
            }
            let mat = if let Some(&idx) = material_index.get(path) {
                idx
            } else {
                let idx = resolved.materials.len();
                let owned = reader.budget.copy(path)?;
                reader.budget.slots::<String>(1)?;
                resolved.materials.push(owned.clone());
                reader.budget.slots::<(String, usize)>(1)?;
                material_index.insert(owned, idx);
                idx
            };
            reader.budget.slots::<(WorldDrawRef, usize)>(1)?;
            resolved.draws.push((draw, mat));
            Ok(())
        })?;
    }
    Ok(resolved)
}

struct ModelDraws {
    meshes: Vec<Vec<String>>,
    skins: Vec<(String, Vec<String>)>,
}

impl ModelDraws {
    fn from_model(model: Model, budget: &mut Budget) -> Result<Self> {
        budget.slots::<Vec<String>>(model.meshes.len())?;
        for mesh in &model.meshes {
            budget.slots::<String>(mesh.primitives.len())?;
            for draw in &mesh.primitives {
                budget.string_of(draw.material.len())?;
            }
        }
        budget.slots::<(String, Vec<String>)>(model.material_groups.len())?;
        for (name, materials) in &model.material_groups {
            budget.string_of(name.len())?;
            budget.slots::<String>(materials.len())?;
            for path in materials {
                budget.string_of(path.len())?;
            }
        }
        Ok(Self {
            meshes: model
                .meshes
                .into_iter()
                .map(|mesh| {
                    mesh.primitives
                        .into_iter()
                        .map(|draw| draw.material)
                        .collect()
                })
                .collect(),
            skins: model.material_groups,
        })
    }

    fn visit(
        &self,
        placement: &WorldPropPlacement,
        index: usize,
        mut visit: impl FnMut(WorldDrawRef, &str) -> Result<()>,
    ) -> Result<()> {
        let skin = placement
            .skin
            .as_deref()
            .and_then(|name| {
                self.skins
                    .iter()
                    .position(|(skin, _)| skin == name)
                    .or_else(|| name.parse::<usize>().ok())
            })
            .filter(|&skin| skin != 0);
        let mut whole = None;
        let mut overrides = HashMap::new();
        for row in &placement.material_overrides {
            if let Some(draw) = row.draw_call {
                overrides.insert((row.mesh, draw), row.material.as_str());
            } else {
                whole.get_or_insert(row.material.as_str());
            }
        }
        let mut at = |mesh, draw_call, original| {
            let material = whole
                .or_else(|| overrides.get(&(mesh, draw_call)).copied())
                .unwrap_or_else(|| skin_material(&self.skins, original, skin));
            visit(
                WorldDrawRef {
                    placement: index,
                    mesh,
                    draw_call,
                },
                material,
            )
        };
        if let Some(draw) = placement.draw_call {
            let material = self
                .meshes
                .first()
                .and_then(|mesh| mesh.get(draw))
                .ok_or_else(|| {
                    malformed(
                        "world",
                        format!(
                            "{}: aggregate draw call {draw} out of range",
                            placement.model
                        ),
                    )
                })?;
            return at(0, draw, material.as_str());
        }
        for (mesh, materials) in self.meshes.iter().enumerate() {
            for (draw, material) in materials.iter().enumerate() {
                at(mesh, draw, material.as_str())?;
            }
        }
        Ok(())
    }
}

struct Reader<'a, S: ?Sized> {
    src: &'a S,
    packages: &'a [&'a Vpk],
    budget: &'a mut Budget,
    bytes_read: u64,
}

impl<S: Source + ?Sized> Reader<'_, S> {
    fn model_missing(
        &mut self,
        path: &str,
        missing: &mut Vec<String>,
    ) -> Result<Option<ModelDraws>> {
        let path = compiled(path);
        let mut scratch = Budget::with_limit("world model", MAX_WORLD_MODEL_BYTES);
        let parsed = Model::read_from_in(self.src, self.packages, &path, &mut scratch);
        charge_world_read(&mut self.bytes_read, scratch.spent(), MAX_WORLD_READ_BYTES)?;
        match parsed {
            Ok(model) => Ok(Some(ModelDraws::from_model(model, self.budget)?)),
            Err(Error::NotFound(_)) => {
                self.budget.slots::<String>(1)?;
                self.budget.string_of(path.len())?;
                missing.push(path);
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::{PlacementSource, WorldMaterialOverride};

    fn placement() -> WorldPropPlacement {
        WorldPropPlacement {
            model: "model.vmdl".into(),
            source: PlacementSource::Entity { lump: 0, entity: 0 },
            transform: super::super::place::IDENTITY,
            tint: [1.0; 4],
            skin: Some("alternate".into()),
            layer: None,
            classname: None,
            draw_call: None,
            material_overrides: Vec::new(),
        }
    }

    #[test]
    fn indexed_overrides_keep_whole_first_and_draw_last_precedence() {
        let model = ModelDraws {
            meshes: vec![vec!["base".into(), "other".into()], vec!["base".into()]],
            skins: vec![
                ("default".into(), vec!["base".into()]),
                ("alternate".into(), vec!["skin".into()]),
            ],
        };
        let mut placement = placement();
        let row = |mesh, draw_call, material: &str| WorldMaterialOverride {
            mesh,
            draw_call,
            material: material.into(),
            linear_tint: None,
        };
        placement.material_overrides = vec![
            row(0, Some(0), "first"),
            row(0, Some(0), "last"),
            row(1, Some(0), "second mesh"),
        ];
        let materials = |placement: &WorldPropPlacement| {
            let mut draws = Vec::new();
            model
                .visit(placement, 7, |draw, material| {
                    draws.push((
                        draw.placement,
                        draw.mesh,
                        draw.draw_call,
                        material.to_owned(),
                    ));
                    Ok(())
                })
                .unwrap();
            draws
        };
        assert_eq!(
            materials(&placement),
            vec![
                (7, 0, 0, "last".into()),
                (7, 0, 1, "other".into()),
                (7, 1, 0, "second mesh".into())
            ]
        );
        placement.material_overrides.clear();
        assert_eq!(materials(&placement)[0].3, "skin");
        placement.material_overrides = vec![
            row(0, Some(0), "draw"),
            row(9, None, "whole first"),
            row(0, None, "whole last"),
        ];
        assert!(
            materials(&placement)
                .iter()
                .all(|draw| draw.3 == "whole first")
        );
        placement.draw_call = Some(1);
        assert_eq!(materials(&placement), vec![(7, 0, 1, "whole first".into())]);
        placement.draw_call = Some(2);
        let error = model.visit(&placement, 7, |_, _| Ok(())).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("aggregate draw call 2 out of range")
        );
    }
}
