//! Bounded particle snapshots and their named attribute streams.
use crate::{
    Budget, Resource,
    bytes::Cursor,
    error::{Result, malformed},
    kv3::Value,
};
use std::borrow::Cow;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};
const WHAT: &str = "vsnap";
/// Maximum points decoded from one snapshot.
pub const MAX_SNAPSHOT_POINTS: usize = 5000;
/// Longest name an [`Snapshot::Unsupported`] carries: the reader cuts what it formats to this, and
/// [`Snapshot::validate`] rejects more, so a snapshot the reader returns always validates.
pub const MAX_UNSUPPORTED_NAME: usize = 512;
const MAX_BYTES: usize = 1024 * 1024;
const MAX_METADATA: usize = 64 * 1024;
const MAX_STREAMS: usize = 64;
const MAX_STRINGS: usize = 128;
const MAX_NAME: usize = 256;

/// A named stream in an attributed particle snapshot, in source coordinates and units.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct SnapshotStream {
    /// The attribute name in DATA, for example `color`, `velocity` or `radius`.
    pub name: String,
    /// One value per particle, in particle order.
    pub values: StreamValues,
}

/// The element types stored in SNAP.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub enum StreamValues {
    /// Single-precision scalars.
    Float(Vec<f32>),
    /// Float triples, including linear colors.
    Vector(Vec<[f32; 3]>),
    /// Signed integer values.
    Int(Vec<i32>),
    /// String table indices.
    String(Vec<u32>),
    /// Bone names indexed into the same string table.
    Bone(Vec<u32>),
    /// Four bone indices and their weights per point.
    Skinning(Vec<Skinning>),
}

/// A point's four influences. Bone indices refer to the snapshot's string table.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Skinning {
    /// Bone indices in source order.
    pub bones: [u16; 4],
    /// A zero weight disables the corresponding index.
    pub weights: [f32; 4],
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
/// Static particle snapshot geometry and optional per-point attributes.
pub enum Snapshot {
    /// Root-skinned local-space geometry.
    Points {
        /// Local positions in particle coordinates.
        positions: Vec<[f32; 3]>,
        /// Optional local normals, one per position.
        normals: Option<Vec<[f32; 3]>>,
    },
    /// A snapshot with additional named attributes, including its authored skin bindings.
    Streams {
        /// Local positions in particle coordinates.
        positions: Vec<[f32; 3]>,
        /// Optional local normals, one per position.
        normals: Option<Vec<[f32; 3]>>,
        /// Other attributes in source order.
        attributes: Vec<SnapshotStream>,
        /// Names referenced by string, bone and skinning streams.
        strings: Vec<String>,
    },
    /// An unknown element type or a geometry-only snapshot requiring non-root skinning.
    Unsupported(String),
}
impl Snapshot {
    /// Reads bounded DATA metadata and raw or compressed SNAP streams.
    pub fn read(resource: &Resource<'_>) -> Result<Self> {
        Self::read_in(resource, &mut Budget::named(WHAT))
    }

    /// Reads a snapshot, charging its metadata, decompression and typed streams to `budget`.
    pub fn read_in(resource: &Resource<'_>, budget: &mut Budget) -> Result<Self> {
        let metadata = resource
            .block(b"DATA")
            .ok_or_else(|| malformed(WHAT, "missing DATA"))?;
        if metadata.len() > MAX_METADATA {
            return Err(malformed(WHAT, "metadata exceeds 64 KiB"));
        }
        let mut metadata_budget = Budget::new(MAX_METADATA.min(budget.left()));
        let document = resource
            .kv3_in(b"DATA", &mut metadata_budget)
            .ok_or_else(|| malformed(WHAT, "DATA is not KV3"))?;
        budget.charge(metadata_budget.spent())?;
        let document = document?;
        let root = document
            .root
            .as_object()
            .ok_or_else(|| malformed(WHAT, "DATA is not an object"))?;
        let count = integer(
            root.get("num_particles"),
            MAX_SNAPSHOT_POINTS,
            "particle count",
        )?;
        let attributes = root
            .get("attributes")
            .and_then(Value::as_array)
            .ok_or_else(|| malformed(WHAT, "missing attributes"))?;
        if attributes.len() > MAX_STREAMS {
            return Err(malformed(WHAT, "too many attribute streams"));
        }
        let strings = match root.get("string_list") {
            Some(v) => v
                .as_array()
                .ok_or_else(|| malformed(WHAT, "invalid string table"))?,
            None => &[],
        };
        if strings.len() > MAX_STRINGS
            || strings
                .iter()
                .any(|v| v.as_str().is_none_or(|s| s.len() > MAX_NAME))
        {
            return Err(malformed(WHAT, "invalid string table"));
        }
        let packed = resource
            .block(b"SNAP")
            .ok_or_else(|| malformed(WHAT, "missing SNAP"))?;
        let bytes = unpack(packed, budget)?;
        read_streams(attributes, &bytes, count, strings, budget)
    }
    /// Validates geometry read back from a serialized cache.
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::Points { positions, normals }
            | Self::Streams {
                positions, normals, ..
            } => {
                if positions.len() > MAX_SNAPSHOT_POINTS
                    || normals.as_ref().is_some_and(|n| n.len() != positions.len())
                {
                    return Err(malformed(WHAT, "invalid point count"));
                }
                if !positions
                    .iter()
                    .flatten()
                    .chain(normals.iter().flatten().flatten())
                    .all(|v| v.is_finite())
                {
                    return Err(malformed(WHAT, "non-finite vector"));
                }
            }
            Self::Unsupported(name) if name.len() > MAX_UNSUPPORTED_NAME => {
                return Err(malformed(WHAT, "unsupported name too long"));
            }
            _ => (),
        }
        if let Self::Streams {
            positions,
            normals,
            attributes,
            strings,
        } = self
        {
            if attributes.len() > MAX_STREAMS - 1 - usize::from(normals.is_some())
                || strings.len() > MAX_STRINGS
                || strings.iter().any(|s| s.len() > MAX_NAME)
            {
                return Err(malformed(WHAT, "invalid stream or string table"));
            }
            for (i, stream) in attributes.iter().enumerate() {
                if stream.name.len() > MAX_NAME
                    || matches!(stream.name.as_str(), "position" | "normal")
                    || attributes[..i]
                        .iter()
                        .any(|other| other.name == stream.name)
                {
                    return Err(malformed(WHAT, "invalid or duplicate attribute name"));
                }
                stream.values.validate(positions.len(), strings.len())?;
            }
        }
        Ok(())
    }
}
/// An unsupported snapshot named by `why`, cut to the limit `validate` enforces (at a character
/// boundary) because the name quotes file text of up to 256 bytes twice.
fn unsupported(mut why: String) -> Snapshot {
    let mut end = why.len().min(MAX_UNSUPPORTED_NAME);
    while !why.is_char_boundary(end) {
        end -= 1;
    }
    why.truncate(end);
    Snapshot::Unsupported(why)
}
fn integer(value: Option<&Value>, max: usize, name: &str) -> Result<usize> {
    value
        .and_then(Value::as_i64)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|n| *n <= max)
        .ok_or_else(|| malformed(WHAT, format!("invalid {name}")))
}
fn unpack<'a>(bytes: &'a [u8], budget: &mut Budget) -> Result<Cow<'a, [u8]>> {
    if bytes.len() > MAX_BYTES * 2 {
        return Err(malformed(WHAT, "packed SNAP too large"));
    }
    let mut input = Cursor::new(bytes, WHAT);
    let header = input.u32()?;
    let size = (header & 0x7fff_ffff) as usize;
    if size > MAX_BYTES {
        return Err(malformed(WHAT, "SNAP exceeds 1 MiB"));
    }
    if header & 0x8000_0000 != 0 {
        if input.remaining() != size {
            return Err(malformed(WHAT, "raw SNAP size mismatch"));
        }
        return Ok(Cow::Borrowed(input.take(size)?));
    }
    budget.bytes(size)?;
    let mut out = Vec::with_capacity(size);
    let (mut mask, mut left) = (0u16, 0u8);
    while out.len() < size {
        if left == 0 {
            mask = input.u16()?;
            left = 16;
        }
        if mask & 1 == 0 {
            out.push(input.u8()?);
        } else {
            let word = input.u16()?;
            let distance = usize::from(word >> 4) + 1;
            let length = usize::from(word & 15) + 3;
            if distance > out.len() || length > size - out.len() {
                return Err(malformed(WHAT, "invalid SNAP back-reference"));
            }
            for _ in 0..length {
                let value = out[out.len() - distance];
                out.push(value);
            }
        }
        mask >>= 1;
        left -= 1;
    }
    if input.remaining() != 0 {
        return Err(malformed(WHAT, "trailing SNAP bytes"));
    }
    Ok(Cow::Owned(out))
}

fn real(cursor: &mut Cursor<'_>) -> Result<f32> {
    let value = f32::from_bits(cursor.u32()?);
    if !value.is_finite() {
        return Err(malformed(WHAT, "non-finite number"));
    }
    Ok(value)
}

impl Skinning {
    fn validate(&self, strings: usize) -> Result<()> {
        if self.weights.iter().any(|v| !v.is_finite() || *v < 0.0)
            || (self.weights.iter().sum::<f32>() - 1.0).abs() > 0.001
        {
            return Err(malformed(WHAT, "invalid skinning weights"));
        }
        if self
            .bones
            .iter()
            .zip(self.weights)
            .any(|(&i, w)| w > 0.0 && usize::from(i) >= strings)
        {
            return Err(malformed(WHAT, "skinning index outside string table"));
        }
        Ok(())
    }
}

impl StreamValues {
    fn validate(&self, count: usize, strings: usize) -> Result<()> {
        let valid = match self {
            Self::Float(v) => v.len() == count && v.iter().all(|x| x.is_finite()),
            Self::Vector(v) => v.len() == count && v.iter().flatten().all(|x| x.is_finite()),
            Self::Int(v) => v.len() == count,
            Self::String(v) | Self::Bone(v) => {
                v.len() == count && v.iter().all(|&i| (i as usize) < strings)
            }
            Self::Skinning(v) => {
                if v.len() != count {
                    return Err(malformed(WHAT, "skinning stream size mismatch"));
                }
                for point in v {
                    point.validate(strings)?;
                }
                true
            }
        };
        if !valid {
            return Err(malformed(WHAT, "invalid attribute stream values"));
        }
        Ok(())
    }
}

fn column<T>(
    bytes: &[u8],
    count: usize,
    size: usize,
    kind: &str,
    budget: &mut Budget,
    read: impl Fn(&mut Cursor<'_>) -> Result<T>,
) -> Result<Vec<T>> {
    if count.checked_mul(size) != Some(bytes.len()) {
        return Err(malformed(WHAT, format!("{kind} stream size mismatch")));
    }
    budget.slots::<T>(count)?;
    let mut cursor = Cursor::new(bytes, WHAT);
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        out.push(read(&mut cursor)?);
    }
    Ok(out)
}

fn read_values(
    kind: &str,
    stream: &[u8],
    count: usize,
    budget: &mut Budget,
) -> Result<Option<StreamValues>> {
    Ok(Some(match kind {
        "float3" | "vector" => {
            StreamValues::Vector(column(stream, count, 12, kind, budget, |c| {
                Ok([real(c)?, real(c)?, real(c)?])
            })?)
        }
        "float" => StreamValues::Float(column(stream, count, 4, kind, budget, real)?),
        "int" => StreamValues::Int(column(stream, count, 4, kind, budget, |c| c.i32())?),
        "string" | "bone" => {
            let indices = column(stream, count, 4, kind, budget, |c| c.u32())?;
            if kind == "bone" {
                StreamValues::Bone(indices)
            } else {
                StreamValues::String(indices)
            }
        }
        "skinning" => StreamValues::Skinning(column(stream, count, 24, kind, budget, |c| {
            Ok(Skinning {
                bones: [c.u16()?, c.u16()?, c.u16()?, c.u16()?],
                weights: [real(c)?, real(c)?, real(c)?, real(c)?],
            })
        })?),
        _ => return Ok(None),
    }))
}

fn read_streams(
    attributes: &[Value],
    bytes: &[u8],
    count: usize,
    strings: &[Value],
    budget: &mut Budget,
) -> Result<Snapshot> {
    let mut positions = None;
    let mut normals = None;
    budget.slots::<SnapshotStream>(attributes.len())?;
    let mut extra = Vec::with_capacity(attributes.len());
    for (i, attr) in attributes.iter().enumerate() {
        let name = attr
            .str_field("name")
            .ok_or_else(|| malformed(WHAT, "missing attribute name"))?;
        let kind = attr
            .str_field("type")
            .ok_or_else(|| malformed(WHAT, "missing attribute type"))?;
        if name.len() > MAX_NAME || kind.len() > MAX_NAME {
            return Err(malformed(WHAT, "attribute name too long"));
        }
        if attributes[..i]
            .iter()
            .any(|a| a.str_field("name") == Some(name))
        {
            return Err(malformed(
                WHAT,
                format!(
                    "duplicate attribute {name:?}; more than eight attributes are supported when their names are distinct"
                ),
            ));
        }
        let start = integer(attr.get("data_offset"), MAX_BYTES, "attribute offset")?;
        let size = integer(attr.get("data_size"), MAX_BYTES, "attribute size")?;
        let end = start
            .checked_add(size)
            .ok_or_else(|| malformed(WHAT, "attribute range overflow"))?;
        let stream = bytes
            .get(start..end)
            .ok_or_else(|| malformed(WHAT, "attribute outside SNAP"))?;
        let values = read_values(kind, stream, count, budget)?;
        match (name, values) {
            ("position", Some(StreamValues::Vector(v))) => positions = Some(v),
            ("normal", Some(StreamValues::Vector(v))) => normals = Some(v),
            (_, None) | ("position" | "normal", _) => {
                budget.string_of(name.len() + kind.len() + 11)?;
                return Ok(unsupported(format!("attribute {name}:{kind}")));
            }
            (_, Some(values)) => {
                values.validate(count, strings.len())?;
                extra.push(SnapshotStream {
                    name: budget.copy(name)?,
                    values,
                });
            }
        }
    }
    let positions = positions.ok_or_else(|| malformed(WHAT, "missing positions"))?;
    snapshot_from_columns(positions, normals, extra, strings, budget)
}

// Keep the compact Points representation for geometry-only snapshots. A caller
// of that older variant can place root-bound points without a skeleton.
fn snapshot_from_columns(
    positions: Vec<[f32; 3]>,
    normals: Option<Vec<[f32; 3]>>,
    extra: Vec<SnapshotStream>,
    strings: &[Value],
    budget: &mut Budget,
) -> Result<Snapshot> {
    if extra.is_empty() {
        return Ok(Snapshot::Points { positions, normals });
    }
    if let [
        SnapshotStream {
            name,
            values: StreamValues::Skinning(bindings),
        },
    ] = extra.as_slice()
        && name == "skinning"
    {
        for point in bindings {
            for (i, weight) in point.bones.into_iter().zip(point.weights) {
                if weight > 0.0 {
                    let bone = strings
                        .get(usize::from(i))
                        .and_then(Value::as_str)
                        .ok_or_else(|| malformed(WHAT, "invalid bone name"))?;
                    if bone != "root" {
                        budget.string_of(bone.len() + 14)?;
                        return Ok(unsupported(format!("skinning bone {bone}")));
                    }
                }
            }
        }
        return Ok(Snapshot::Points { positions, normals });
    }
    budget.slots::<String>(strings.len())?;
    let mut names = Vec::with_capacity(strings.len());
    for value in strings {
        names.push(
            budget.copy(
                value
                    .as_str()
                    .ok_or_else(|| malformed(WHAT, "invalid bone name"))?,
            )?,
        );
    }
    Ok(Snapshot::Streams {
        positions,
        normals,
        attributes: extra,
        strings: names,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attribute(name: &str, kind: &str, offset: i32, size: i32) -> Value {
        Value::object([
            ("name", Value::from(name)),
            ("type", Value::from(kind)),
            ("data_offset", Value::from(offset)),
            ("data_size", Value::from(size)),
        ])
    }

    #[test]
    fn attributed_snapshot_preserves_scalar_vector_and_named_bone_streams() {
        let attrs = [
            attribute("position", "float3", 0, 12),
            attribute("color", "vector", 12, 12),
            attribute("radius", "float", 24, 4),
            attribute("bone", "bone", 28, 4),
            attribute("skinning", "skinning", 32, 24),
        ];
        let mut bytes = [0u8; 56];
        bytes[16..20].copy_from_slice(&0.25f32.to_le_bytes());
        bytes[24..28].copy_from_slice(&3.0f32.to_le_bytes());
        bytes[40..44].copy_from_slice(&1.0f32.to_le_bytes());
        let strings = [Value::from("arm")];
        let read = |b: &[u8], budget: &mut Budget| read_streams(&attrs, b, 1, &strings, budget);
        let snapshot = read(&bytes, &mut Budget::default()).unwrap();
        snapshot.validate().unwrap();
        let Snapshot::Streams {
            attributes,
            strings,
            ..
        } = snapshot
        else {
            panic!("expected streams")
        };
        assert_eq!(strings, ["arm"]);
        assert_eq!(
            attributes[0].values,
            StreamValues::Vector(vec![[0.0, 0.25, 0.0]])
        );
        assert_eq!(attributes[1].values, StreamValues::Float(vec![3.0]));
        assert_eq!(attributes[2].values, StreamValues::Bone(vec![0]));
        assert_eq!(
            attributes[3].values,
            StreamValues::Skinning(vec![Skinning {
                bones: [0; 4],
                weights: [1.0, 0.0, 0.0, 0.0]
            }])
        );
        assert!(read(&bytes, &mut Budget::new(3)).is_err());
        assert!(read(&bytes[..55], &mut Budget::default()).is_err());
        bytes[28] = 3;
        assert!(read(&bytes, &mut Budget::default()).is_err());
        bytes[28] = 0;
        bytes[16..20].copy_from_slice(&f32::INFINITY.to_le_bytes());
        assert!(read(&bytes, &mut Budget::default()).is_err());
    }

    #[test]
    fn compressed_snapshot_refuses_output_larger_than_caller_budget() {
        let bytes = [1, 0, 0, 0, 0, 0, 9];
        assert_eq!(unpack(&bytes, &mut Budget::new(1)).unwrap().as_ref(), [9]);
        assert!(unpack(&bytes, &mut Budget::new(0)).is_err());
    }
}
