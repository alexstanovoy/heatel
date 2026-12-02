//! Bake controller tracks through mesh-local flex rules into interleaved glTF weights.
use std::collections::HashMap;

use super::{JSON_ITEM, bad};
use crate::anim::{Keys, MorphTrack};
use crate::coords::{max_ordered, min_ordered};
use crate::face::{Flex, Op, Target};
use crate::{Budget, Result};

pub(super) struct FaceMesh<'a> {
    pub node: usize,
    pub flex: &'a Flex,
    pub targets: &'a [Target],
}

type TrackMap<'a> = HashMap<&'a str, &'a Keys<1>>;
type WeightSamples = (Vec<f32>, Vec<f32>);

pub(super) fn controller_tracks<'a>(
    tracks: &'a [MorphTrack],
    budget: &mut Budget,
    work: &mut Budget,
) -> Result<TrackMap<'a>> {
    budget.slots::<(&str, &Keys<1>)>(tracks.len().saturating_mul(2))?;
    let mut map = HashMap::with_capacity(tracks.len());
    for track in tracks {
        work.charge(1 + track.name.len())?;
        map.insert(track.name.as_str(), &track.keys);
    }
    Ok(map)
}

impl FaceMesh<'_> {
    pub fn sample(
        &self,
        by_name: &TrackMap,
        budget: &mut Budget,
        work: &mut Budget,
    ) -> Result<Option<WeightSamples>> {
        let flex = self.flex;
        if flex.rules.is_empty() {
            return Ok(None);
        }
        budget.slots::<Option<&Keys<1>>>(flex.controllers.len())?;
        let mut tracks = Vec::with_capacity(flex.controllers.len());
        for controller in &flex.controllers {
            work.charge(1 + controller.name.len())?;
            tracks.push(by_name.get(controller.name.as_str()).copied());
        }
        let count = tracks
            .iter()
            .flatten()
            .try_fold(0usize, |n, keys| n.checked_add(keys.times.len()))
            .ok_or_else(|| bad("morph key count overflow"))?;
        if count == 0 {
            return Ok(None);
        }
        // Merge independently reduced controller timelines. Each changing input still has a key
        // on every authored frame, including the frame immediately before a held value changes.
        work.charge(count.saturating_mul(1 + count.ilog2() as usize))?;
        budget.slots::<f32>(count)?;
        let mut times = Vec::with_capacity(count);
        for track in tracks.iter().flatten() {
            times.extend_from_slice(&track.times);
        }
        times.sort_unstable_by(f32::total_cmp);
        times.dedup();
        let per_frame = flex.rules.iter().fold(
            self.targets.len().saturating_add(flex.descs.len()),
            |n, (_, ops)| n.saturating_add(1 + ops.len()),
        );
        work.charge(
            times
                .len()
                .saturating_mul(per_frame.saturating_add(tracks.len())),
        )?;
        let count = times
            .len()
            .checked_mul(self.targets.len())
            .ok_or_else(|| bad("morph weight count overflow"))?;
        // Weight scratch, serialized floats and the binary buffer; likewise for the shared time accessor.
        budget.slots::<[f32; 3]>(count)?;
        budget.slots::<[f32; 3]>(times.len())?;
        budget.bytes(6 * JSON_ITEM)?;
        budget.slots::<f32>(flex.controllers.len().saturating_add(flex.descs.len()))?;
        budget.slots::<usize>(tracks.len())?;
        let depth = flex
            .rules
            .iter()
            .map(|(_, ops)| ops.len())
            .max()
            .unwrap_or(0);
        budget.slots::<f32>(depth)?;
        let mut stack = Vec::with_capacity(depth);
        let mut cursors = vec![0; tracks.len()];
        let mut values = vec![0.0; tracks.len()];
        let mut descs = vec![0.0; flex.descs.len()];
        let mut weights = Vec::with_capacity(count);
        for &t in &times {
            for ((value, cursor), track) in values.iter_mut().zip(&mut cursors).zip(&tracks) {
                if let Some(keys) = track {
                    *value = scalar(keys, cursor, t);
                }
            }
            descs.fill(0.0);
            for (desc, ops) in &flex.rules {
                let weight = evaluate(ops, &values, &descs, &mut stack)?;
                *descs
                    .get_mut(*desc)
                    .ok_or_else(|| bad("flex rule destination"))? = weight;
            }
            for target in self.targets {
                weights.push(
                    *descs
                        .get(target.desc)
                        .ok_or_else(|| bad("morph target description"))?,
                );
            }
        }
        Ok(Some((times, weights)))
    }
}

// The writer validates finite keys and strictly increasing times before sampling.
fn scalar(keys: &Keys<1>, cursor: &mut usize, t: f32) -> f32 {
    if t < keys.times[0] {
        return 0.0;
    }
    while keys.times.get(*cursor + 1).is_some_and(|next| *next <= t) {
        *cursor += 1;
    }
    let a = keys.values[*cursor][0];
    let Some(&end) = keys.times.get(*cursor + 1) else {
        return a;
    };
    let start = keys.times[*cursor];
    let f = (t - start) / (end - start);
    a * (1.0 - f) + keys.values[*cursor + 1][0] * f
}

// A caller can also construct the public Flex and Op values directly.
fn evaluate(ops: &[Op], controllers: &[f32], descs: &[f32], stack: &mut Vec<f32>) -> Result<f32> {
    stack.clear();
    let pop = |stack: &mut Vec<f32>| stack.pop().ok_or_else(|| bad("flex rule stack underflow"));
    for op in ops {
        let value = match *op {
            Op::Const(v) => v,
            Op::Fetch1(i) => *controllers
                .get(i)
                .ok_or_else(|| bad("flex controller index"))?,
            Op::Fetch2(i) => *descs.get(i).ok_or_else(|| bad("flex description index"))?,
            Op::Neg => -pop(stack)?,
            binary => {
                let b = pop(stack)?;
                let a = pop(stack)?;
                match binary {
                    Op::Add => a + b,
                    Op::Sub => a - b,
                    Op::Mul => a * b,
                    Op::Div if b <= 1e-4 => 0.0,
                    Op::Div => a / b,
                    Op::Max => max_ordered(a, b),
                    Op::Min => min_ordered(a, b),
                    _ => return Err(bad("invalid binary flex operation")),
                }
            }
        };
        if !value.is_finite() {
            return Err(bad("non-finite flex rule result"));
        }
        stack.push(value);
    }
    match stack.as_slice() {
        [weight] => Ok(*weight),
        _ => Err(bad("flex rule result count")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::face::Controller;

    #[test]
    fn flex_weight_comparisons_order_signed_zero() {
        let mut stack = Vec::new();
        for (a, b) in [(0.0, -0.0), (-0.0, 0.0)] {
            for (op, expected) in [(Op::Min, -0.0f32), (Op::Max, 0.0f32)] {
                let ops = std::hint::black_box([Op::Const(a), Op::Const(b), op]);
                let weight = evaluate(&ops, &[], &[], &mut stack).unwrap();
                assert_eq!(weight.to_bits(), expected.to_bits());
            }
        }
    }

    #[test]
    fn bindings_follow_controller_names_and_mesh_target_order() {
        let controller = |name: &str| Controller {
            name: name.into(),
            min: 0.0,
            max: 1.0,
        };
        let flex = Flex {
            descs: vec!["left".into(), "right".into()],
            controllers: vec![controller("raise"), controller("part")],
            rules: vec![
                (0, vec![Op::Fetch1(0)]),
                (1, vec![Op::Fetch1(1), Op::Fetch2(0), Op::Mul]),
            ],
        };
        let target = |desc| Target {
            desc,
            positions: Vec::new(),
            normals: Vec::new(),
        };
        let mesh = FaceMesh {
            node: 0,
            flex: &flex,
            targets: &[target(1), target(0)],
        };
        let raise = Keys {
            times: vec![0.0, 1.0],
            values: vec![[0.0], [1.0]],
        };
        let part = Keys {
            times: vec![0.0, 0.5],
            values: vec![[1.0], [0.5]],
        };
        let map = HashMap::from([("part", &part), ("raise", &raise)]);
        let (times, weights) = mesh
            .sample(&map, &mut Budget::default(), &mut Budget::default())
            .unwrap()
            .unwrap();
        assert_eq!(times, [0.0, 0.5, 1.0]);
        assert_eq!(weights, [0.0, 0.0, 0.25, 0.5, 0.5, 1.0]);
        assert!(
            mesh.sample(&map, &mut Budget::new(1), &mut Budget::default())
                .is_err()
        );
        assert!(
            mesh.sample(&map, &mut Budget::default(), &mut Budget::new(1))
                .is_err()
        );
    }

    #[test]
    fn audit_division_uses_valves_positive_denominator_threshold() {
        for (denominator, expected) in [(-2.0, 0.0), (0.0, 0.0), (0.0001, 0.0), (0.5, 4.0)] {
            let ops = [Op::Const(2.0), Op::Const(denominator), Op::Div];
            assert_eq!(evaluate(&ops, &[], &[], &mut Vec::new()).unwrap(), expected);
        }
    }

    #[test]
    fn audit_unmatched_controllers_still_consume_binding_work() {
        let flex = Flex {
            controllers: vec![Controller {
                name: "blink_left".into(),
                min: 0.0,
                max: 1.0,
            }],
            rules: vec![(0, vec![Op::Fetch1(0)])],
            descs: vec!["blink".into()],
        };
        let face = FaceMesh {
            node: 0,
            flex: &flex,
            targets: &[],
        };
        assert!(
            face.sample(&HashMap::new(), &mut Budget::default(), &mut Budget::new(1))
                .is_err()
        );
    }

    #[test]
    fn audit_clip_without_any_bound_channels_cannot_emit_an_empty_animation() {
        let clip = crate::anim::Clip {
            name: "unbound".into(),
            tracks: crate::anim::ClipTracks {
                bones: Vec::new(),
                morphs: vec![MorphTrack {
                    name: "blink".into(),
                    keys: Keys {
                        times: vec![0.0],
                        values: vec![[1.0]],
                    },
                }],
            },
        };
        assert!(
            super::super::Builder::default()
                .animation(&clip, &[], &mut Budget::default(), &mut Budget::default())
                .is_err()
        );
    }
    #[test]
    fn audit_morph_json_cost_includes_each_draw_and_exported_names() {
        use crate::face::MorphSet;
        use crate::kv3::Value;
        use crate::model::{Mesh, Primitive};
        use crate::vertices::Vertices;
        let draw = || Primitive {
            vertices: 0,
            indices: vec![0, 1, 2],
            material: String::new(),
            tint: None,
        };
        let mut set =
            MorphSet::read(&Value::object([("m_nWidth", 3), ("m_nHeight", 1)]), "").unwrap();
        set.flex.descs.push("blink".into());
        let mut mesh = Mesh {
            name: "head".into(),
            vertices: vec![Vertices {
                positions: vec![[0.0; 3]; 3],
                ..Default::default()
            }],
            primitives: vec![draw()],
            morph: Some(set),
            targets: vec![Target {
                desc: 0,
                positions: vec![[0.0; 3]; 3],
                normals: vec![[0.0; 3]; 3],
            }],
        };
        let first = super::super::check_targets(&mesh).unwrap();
        mesh.primitives.push(draw());
        let second = super::super::check_targets(&mesh).unwrap();
        assert!(second >= first + JSON_ITEM);
        mesh.morph.as_mut().unwrap().flex.descs[0].push_str("_left");
        assert!(super::super::check_targets(&mesh).unwrap() >= second + 10);
    }

    #[test]
    fn invalid_flex_operands_and_nonfinite_products_are_errors() {
        for ops in [
            vec![Op::Mul],
            vec![Op::Fetch2(1)],
            vec![Op::Const(f32::MAX), Op::Const(2.0), Op::Mul],
        ] {
            assert!(evaluate(&ops, &[], &[], &mut Vec::new()).is_err());
        }
    }
}
