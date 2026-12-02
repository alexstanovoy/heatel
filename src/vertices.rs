//! One vertex buffer's attributes in glTF's frame (Y up, metres; Source is Z up, inches), named
//! as Source2Viewer names them: `POSITION`, `NORMAL`, `TANGENT`, `TEXCOORD_n` for the
//! two-component texture coordinates, `COLOR_0`, and `_<SEMANTIC>_n` for everything else (the
//! terrain's blend weights are `_TEXCOORD_1` to `_TEXCOORD_3`).

use std::collections::HashMap;
use std::sync::Arc;

use crate::budget::Budget;
use crate::coords::{self, TO_GLTF, finite, max_ordered, rotate};
use crate::error::{Result, malformed};
use crate::vbib::{self, Buffer, Field};

/// How far a normal or tangent may be from unit length before it counts as broken (the glTF
/// validator's threshold).
const UNIT_LENGTH: f32 = 0.00674;

/// One vertex buffer, decoded and converted.
#[derive(Clone, Default)]
pub struct Vertices {
    /// Positions in metres, glTF's frame.
    pub positions: Vec<[f32; 3]>,
    /// Unit normals, when the buffer has them.
    pub normals: Option<Vec<[f32; 3]>>,
    /// Tangents with their handedness in `w`, when the buffer has them.
    pub tangents: Option<Vec<[f32; 4]>>,
    /// `TEXCOORD_0`, `TEXCOORD_1`, ...
    pub uvs: Vec<Vec<[f32; 2]>>,
    /// The other attributes, in buffer order.
    pub extra: Vec<Attribute>,
    /// Bone joints and weights, when the buffer is skinned.
    pub skin: Option<Skin>,
    /// The second set of up to four influences for an eight-influence buffer.
    pub skin_secondary: Option<Skin>,
    /// Authored inverse bind transforms shared by the skinned buffers of the same mesh.
    pub inverse_bind_matrices: Option<Arc<[InverseBind]>>,
}

/// An attribute glTF does not define, or one it does beyond the above (`COLOR_0`).
#[derive(Clone)]
pub struct Attribute {
    /// Its glTF attribute name (`COLOR_0`, `_BLENDINDICES`, ...).
    pub name: String,
    /// Components per vertex, 1 to 4; the unused ones of `values` are 0.
    pub width: usize,
    /// Its values, one per vertex.
    pub values: Vec<[f32; 4]>,
}

/// One set of four joint influences per vertex. Weights sum to 1 across both sets.
#[derive(Clone)]
pub struct Skin {
    /// Indices into the model's bones.
    pub joints: Vec<[u16; 4]>,
    /// Each joint's weight.
    pub weights: Vec<[f32; 4]>,
}

/// A mesh-specific inverse bind transform in glTF's frame.
#[derive(Clone, Copy, PartialEq)]
pub struct InverseBind {
    /// Index into the model's bones.
    pub joint: u16,
    /// Column-major affine transform.
    pub matrix: [f32; 16],
}

impl Vertices {
    /// How many vertices it holds.
    pub fn len(&self) -> usize {
        self.positions.len()
    }

    /// Whether it holds none.
    pub fn is_empty(&self) -> bool {
        self.positions.is_empty()
    }
}

/// A vertex buffer's attributes in glTF's frame; bone indices mapped to model bones through
/// `joints` when the mesh has `weight_count` weights per vertex. What each attribute takes
/// while it is read is charged to `budget` first: a small file may list one attribute many
/// times over a large buffer.
pub(crate) fn convert(
    buffer: &Buffer,
    joints: Option<&[Option<u16>]>,
    weight_count: usize,
    budget: &mut Budget,
) -> Result<Vertices> {
    convert_streams(&[buffer], joints, weight_count, budget)
}

/// One or more co-bound vertex streams merged into one glTF vertex buffer.
pub(crate) fn convert_streams(
    buffers: &[&Buffer],
    joints: Option<&[Option<u16>]>,
    weight_count: usize,
    budget: &mut Budget,
) -> Result<Vertices> {
    let Some(first) = buffers.first() else {
        return Ok(Vertices::default());
    };
    let count = first.count;
    for buffer in &buffers[1..] {
        if buffer.count != count {
            return Err(malformed(
                "mesh buffer",
                format!(
                    "bound vertex streams have unequal lengths ({} vs {})",
                    count, buffer.count
                ),
            ));
        }
    }
    let mut out = Vertices::default();
    let fields = buffers
        .iter()
        .enumerate()
        .flat_map(|(stream, buffer)| buffer.fields.iter().map(move |field| (stream, field)));
    let field_count = fields.clone().count();
    budget.slots::<(usize, &Field)>(field_count)?;
    let mut fields: Vec<_> = fields.collect();
    fields.sort_by_key(|&(stream, f)| (f.index, stream, f.offset));
    let mut counters: HashMap<String, u32> = HashMap::new();
    // Read as four floats a vertex, kept as up to four.
    let per_attribute = count.saturating_mul(2 * size_of::<[f32; 4]>());
    for (stream, field) in fields {
        let buffer = buffers[stream];
        budget.bytes(per_attribute)?;
        if matches!(
            field.semantic.as_str(),
            "BLENDINDICES" | "BLENDWEIGHT" | "BLENDWEIGHTS"
        ) {
            continue;
        }
        if field.semantic == "NORMAL" {
            let (normals, tangents) = buffer.normals_tangents(field)?;
            out.normals = Some(normals.into_iter().map(direction).collect());
            if let Some(tangents) = tangents {
                out.tangents = Some(tangents.into_iter().map(tangent).collect());
            }
            continue;
        }
        let width = vbib::components(field.format).ok_or_else(|| {
            malformed(
                "mesh buffer",
                format!("{} format {}", field.semantic, field.format),
            )
        })?;
        let name = attribute_name(field, width, &mut counters)?;
        let values = buffer.floats(field)?.into_iter();
        match (name.as_str(), width) {
            ("POSITION", 3) => {
                out.positions = values
                    .map(|v| coords::position([v[0], v[1], v[2]]))
                    .collect();
            }
            ("TANGENT", 4) => out.tangents = Some(values.map(tangent).collect()),
            (uv, 2) if uv.starts_with("TEXCOORD_") => {
                out.uvs
                    .push(values.map(|v| [v[0], v[1]].map(finite)).collect());
            }
            ("POSITION" | "TANGENT", _) => {
                return Err(malformed(
                    "mesh buffer",
                    format!("{name} of {width} components"),
                ));
            }
            _ => out.extra.push(Attribute {
                name,
                width,
                values: values.map(|v| v.map(finite)).collect(),
            }),
        }
    }
    let indices_field = buffers.iter().find_map(|buffer| {
        buffer
            .field("BLENDINDICES", 0)
            .map(|field| (*buffer, field))
    });
    if let (Some(table), Some((indices_buf, indices))) = (joints, indices_field) {
        let weights_field = buffers
            .iter()
            .find_map(|buffer| blend_weights(buffer).map(|field| (*buffer, field)));
        if matches!(
            indices.format,
            vbib::R16G16B16A16_UINT | vbib::R32G32B32A32_SINT
        ) {
            budget.slots::<([u16; 8], [f32; 8])>(count)?;
            let (primary, secondary) =
                wide_skin(indices_buf, weights_field, table, indices, weight_count)?;
            out.skin = Some(primary);
            out.skin_secondary = Some(secondary);
        } else {
            budget.bytes(per_attribute.saturating_mul(2))?;
            out.skin = Some(skin(
                indices_buf,
                weights_field,
                table,
                indices,
                weight_count,
            )?);
        }
    }
    Ok(out)
}

/// Source2Viewer's attribute name of `field`; `counters` counts the names given so far.
fn attribute_name(
    field: &Field,
    width: usize,
    counters: &mut HashMap<String, u32>,
) -> Result<String> {
    let semantic = field.semantic.as_str();
    let mut name = match semantic {
        "TEXCOORD" if width == 2 => "TEXCOORD".to_owned(),
        "COLOR" if field.index == 0 => "COLOR".to_owned(),
        "COLOR" => "_COLOR".to_owned(),
        "POSITION" | "TANGENT" => semantic.to_owned(),
        _ => format!("_{semantic}"),
    };
    // glTF has no scalar attributes of its own.
    if width == 1 && !name.starts_with('_') {
        name.insert(0, '_');
    }
    let counter = counters.entry(name.clone()).or_default();
    let count = *counter;
    *counter += 1;
    if field.index > 0 && name.starts_with('_') {
        Ok(format!("{name}_{}", field.index))
    } else if matches!(semantic, "TEXCOORD" | "COLOR") {
        Ok(format!("{name}_{count}"))
    } else if count > 0 {
        Err(malformed("mesh buffer", format!("{semantic} twice")))
    } else {
        Ok(name)
    }
}

/// A unit vector in glTF's frame; one that is not of unit length becomes straight down.
fn direction(v: [f32; 3]) -> [f32; 3] {
    let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let unit = if (length - 1.0).abs() > UNIT_LENGTH {
        [0.0, 0.0, -1.0]
    } else {
        v
    };
    rotate(TO_GLTF, unit).map(finite)
}

/// A tangent (w the bitangent's sign) in glTF's frame, fixed as [`direction`] fixes normals.
fn tangent(t: [f32; 4]) -> [f32; 4] {
    let [x, y, z] = direction([t[0], t[1], t[2]]);
    [x, y, z, finite(t[3])]
}

fn blend_weights(buffer: &Buffer) -> Option<&Field> {
    buffer
        .field("BLENDWEIGHT", 0)
        .or(buffer.field("BLENDWEIGHTS", 0))
}

fn skin(
    buffer: &Buffer,
    weights_source: Option<(&Buffer, &Field)>,
    table: &[Option<u16>],
    indices: &Field,
    weight_count: usize,
) -> Result<Skin> {
    let weights = match weights_source {
        Some((weights_buf, field)) => weights_buf.floats(field)?,
        None => vec![equal_weights(weight_count); buffer.count],
    };
    let (joints, weights) = buffer
        .joints(indices)?
        .into_iter()
        .zip(weights)
        .map(|(j, w)| normalize_skin(table, j, w))
        .unzip();
    Ok(Skin { joints, weights })
}

fn wide_skin(
    buffer: &Buffer,
    weights_source: Option<(&Buffer, &Field)>,
    table: &[Option<u16>],
    field: &Field,
    weight_count: usize,
) -> Result<(Skin, Skin)> {
    let joints = buffer.wide_joints(field)?;
    let weights = weights_source
        .map(|(weights_buf, field)| weights_buf.wide_weights(field))
        .transpose()?;
    let equal = equal_weights::<8>(weight_count);
    let mut primary = Skin {
        joints: Vec::with_capacity(buffer.count),
        weights: Vec::with_capacity(buffer.count),
    };
    let mut secondary = Skin {
        joints: Vec::with_capacity(buffer.count),
        weights: Vec::with_capacity(buffer.count),
    };
    let mut stored_weights = weights.into_iter().flatten();
    for joints in joints {
        let (joints, weights) =
            normalize_skin(table, joints, stored_weights.next().unwrap_or(equal));
        primary.joints.push(std::array::from_fn(|i| joints[i]));
        primary.weights.push(std::array::from_fn(|i| weights[i]));
        secondary
            .joints
            .push(std::array::from_fn(|i| joints[i + 4]));
        secondary
            .weights
            .push(std::array::from_fn(|i| weights[i + 4]));
    }
    Ok((primary, secondary))
}

fn equal_weights<const N: usize>(count: usize) -> [f32; N] {
    let count = count.clamp(1, N);
    let share = 1.0 / count as f32;
    std::array::from_fn(|i| if i < count { share } else { 0.0 })
}

/// Folds repeated bones into their first slot and normalizes the weights to sum to 1, as glTF
/// requires; unused slots get bone 0 and weight 0.
fn normalize_skin<const N: usize>(
    table: &[Option<u16>],
    joints: [u16; N],
    weights: [f32; N],
) -> ([u16; N], [f32; N]) {
    let mut joints = joints.map(|joint| {
        table
            .get(usize::from(joint))
            .copied()
            .flatten()
            .unwrap_or(0)
    });
    let mut weights = weights.map(|weight| f64::from(max_ordered(finite(weight), 0.0)));
    for i in 0..N {
        if let Some(previous) = (0..i).find(|&j| joints[j] == joints[i] && weights[j] > 0.0) {
            weights[previous] += weights[i];
            weights[i] = 0.0;
        }
        if weights[i] == 0.0 {
            joints[i] = 0;
        }
    }
    let sum: f64 = weights.iter().sum();
    let weights = if sum > 0.0 {
        weights.map(|weight| (weight / sum) as f32)
    } else {
        equal_weights(1)
    };
    for (joint, &weight) in joints.iter_mut().zip(&weights) {
        if weight == 0.0 {
            *joint = 0;
        }
    }
    (joints, weights)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalized_skin_writes_positive_zero_for_unused_weights() {
        let joints = [0, 1, 2, 3];
        let weights = std::hint::black_box([1.0, -0.0, 0.0, -1.0]);
        let (_, weights) = normalize_skin(&[Some(0), Some(1), Some(2), Some(3)], joints, weights);
        assert_eq!(weights.map(f32::to_bits), [1.0f32.to_bits(), 0, 0, 0]);
    }

    #[test]
    fn normalize_skin_zeros_joint_when_extreme_weight_underflows_to_zero() {
        let table = [Some(0u16), Some(5), Some(7), Some(9)];
        let (joints, weights) = normalize_skin(&table, [0, 1, 2, 3], [1e38, 1e-30, 0.0, 0.0]);
        assert_eq!(weights, [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(joints, [0, 0, 0, 0]);
    }

    #[test]
    fn normalize_skin_merges_duplicates_across_eight_influences() {
        let table: [Option<u16>; 8] = std::array::from_fn(|i| Some(i as u16));
        let (joints, weights) = normalize_skin(
            &table,
            [2, 3, 2, 4, 3, 5, 2, 6],
            [0.2, 0.1, 0.2, 0.1, 0.1, 0.1, 0.1, 0.1],
        );
        assert_eq!(joints, [2, 3, 0, 4, 0, 5, 0, 6]);
        assert!((weights[0] - 0.5).abs() < 1e-6);
        assert!((weights[1] - 0.2).abs() < 1e-6);
        assert_eq!(weights[2], 0.0);
        assert_eq!(weights[4], 0.0);
        assert_eq!(weights[6], 0.0);
        assert!((weights.iter().sum::<f32>() - 1.0).abs() < 1e-6);
    }
}
