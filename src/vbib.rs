//! Vertex and index buffers of Source 2 meshes: the descriptions a model's `CTRL` block (or an
//! older binary `VBIB`/`MBUF` block) gives, their data (raw, zstd and/or meshopt compressed), and
//! the attribute formats Dota's meshes use.

use crate::budget::Budget;
use crate::bytes::{Cursor, half_to_f32};
use crate::error::{Result, malformed};
use crate::kv3::{self, Value};
use crate::meshopt;
use crate::resource::Resource;

/// Largest decoded buffer accepted.
const MAX_BUFFER: usize = 256 << 20;
/// Binary buffer size flags: meshopt when clear, zstd when set; the rest is the stride.
const FLAG_NOT_MESHOPT: u32 = 0x400_0000;
const FLAG_ZSTD: u32 = 0x800_0000;
const STRIDE_MASK: u32 = 0x3FF_FFFF;

// DXGI formats of vertex attributes.
pub(crate) const R32G32B32A32_FLOAT: u32 = 2;
pub(crate) const R32G32B32A32_SINT: u32 = 4;
pub(crate) const R32G32B32_FLOAT: u32 = 6;
pub(crate) const R16G16B16A16_FLOAT: u32 = 10;
pub(crate) const R16G16B16A16_UNORM: u32 = 11;
pub(crate) const R16G16B16A16_UINT: u32 = 12;
pub(crate) const R16G16B16A16_SINT: u32 = 14;
pub(crate) const R32G32_FLOAT: u32 = 16;
pub(crate) const R8G8B8A8_UNORM: u32 = 28;
pub(crate) const R8G8B8A8_UINT: u32 = 30;
pub(crate) const R16G16_FLOAT: u32 = 34;
pub(crate) const R16G16_UNORM: u32 = 35;
pub(crate) const R16G16_SNORM: u32 = 37;
pub(crate) const R16G16_SINT: u32 = 38;
pub(crate) const R32_FLOAT: u32 = 41;
pub(crate) const R32_UINT: u32 = 42;

/// Components per vertex of an attribute stored as `format`, for the formats
/// [`Buffer::floats`] reads.
pub(crate) fn components(format: u32) -> Option<usize> {
    match format {
        R32G32B32A32_FLOAT | R16G16B16A16_FLOAT | R8G8B8A8_UNORM => Some(4),
        R32G32B32_FLOAT => Some(3),
        R32G32_FLOAT | R16G16_FLOAT | R16G16_UNORM | R16G16_SNORM => Some(2),
        R32_FLOAT => Some(1),
        _ => None,
    }
}

/// One vertex or index buffer, decoded.
#[derive(Clone, Debug)]
pub struct Buffer {
    /// How many elements it holds.
    pub count: usize,
    /// Bytes per element.
    pub stride: usize,
    /// Its vertex attributes (none for an index buffer).
    pub fields: Vec<Field>,
    /// The decoded elements, `count * stride` bytes.
    pub data: Vec<u8>,
}

/// One vertex attribute of a [`Buffer`]; `semantic` is upper case (`POSITION`, `TEXCOORD`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    /// The attribute's semantic.
    pub semantic: String,
    /// Its semantic index (`TEXCOORD` 1 is the second UV set).
    pub index: u32,
    /// Its DXGI format id.
    pub format: u32,
    /// Its byte offset in an element.
    pub offset: usize,
}

/// Reads one vertex's attribute from its bytes.
type Read<T> = fn(&[u8]) -> T;
/// Normals, and tangents with the bitangent sign in w when the format has them.
type NormalsTangents = (Vec<[f32; 3]>, Option<Vec<[f32; 4]>>);

/// How a buffer's bytes are stored.
struct Packing {
    meshopt: bool,
    zstd: bool,
}

/// `count` elements of `stride` bytes decoded from `stored`, charged to `budget` first.
fn decode(
    stored: &[u8],
    (count, stride): (usize, usize),
    vertex: bool,
    has_layout: bool,
    packing: Packing,
    budget: &mut Budget,
) -> Result<Vec<u8>> {
    if stride == 0 && count != 0 {
        // Compiled placeholder vertex streams can retain an element count for their draws.
        if vertex && !has_layout && stored.is_empty() && !packing.meshopt && !packing.zstd {
            return Ok(Vec::new());
        }
        return Err(malformed("mesh buffer", "nonempty buffer with zero stride"));
    }
    let len = count
        .checked_mul(stride)
        .filter(|&len| len <= MAX_BUFFER)
        .ok_or_else(|| malformed("mesh buffer", format!("{count} × {stride} bytes")))?;
    budget.bytes(len)?;
    let unzipped;
    let mut bytes = stored;
    if packing.zstd {
        unzipped = kv3::zstd_to_vec(stored, len, budget)?;
        bytes = &unzipped;
    }
    if !packing.meshopt {
        if bytes.len() != len {
            return Err(malformed(
                "mesh buffer",
                format!("{} bytes, expected {len}", bytes.len()),
            ));
        }
        return Ok(bytes.to_vec());
    }
    if vertex {
        meshopt::decode_vertex_buffer(bytes, count, stride)
    } else {
        meshopt::decode_index_buffer(bytes, count, stride)
    }
}

/// A buffer description from CTRL or standalone mesh DATA, with inline or indexed bytes.
pub(crate) fn from_ctrl(
    resource: &Resource,
    desc: &Value,
    vertex: bool,
    budget: &mut Budget,
) -> Result<Buffer> {
    let field_usize = |key: &str| {
        desc.usize_field(key)
            .ok_or_else(|| malformed("mesh buffer", format!("no {key}")))
    };
    let count = field_usize("m_nElementCount")?;
    let stride = field_usize("m_nElementSizeInBytes")?;
    let flag = |key: &str| desc.get(key).and_then(Value::as_bool).unwrap_or(false);
    let inline = desc
        .get("m_pData")
        .filter(|value| !matches!(value.unflagged(), Value::Null));
    let (stored, packing) = match inline {
        Some(inline) => {
            let bytes = inline
                .as_blob()
                .ok_or_else(|| malformed("mesh buffer", "m_pData is not a blob"))?;
            let packing = Packing {
                meshopt: count.checked_mul(stride) != Some(bytes.len()),
                zstd: false,
            };
            (bytes, packing)
        }
        None => {
            let index = field_usize("m_nBlockIndex")?;
            let block = resource
                .blocks()
                .get(index)
                .ok_or_else(|| malformed("mesh buffer", format!("no block {index}")))?;
            let packing = Packing {
                meshopt: flag("m_bMeshoptCompressed"),
                zstd: flag("m_bCompressedZSTD"),
            };
            (resource.bytes(block)?, packing)
        }
    };
    let layout = desc.array("m_inputLayoutFields");
    let data = decode(
        stored,
        (count, stride),
        vertex,
        !layout.is_empty(),
        packing,
        budget,
    )?;
    budget.slots::<Buffer>(1)?;
    budget.slots::<Field>(layout.len())?;
    let mut fields = Vec::with_capacity(layout.len());
    for field in layout {
        fields.push(field_from_kv3(field, budget)?);
    }
    Ok(Buffer {
        count,
        stride,
        fields,
        data,
    })
}

fn uppercase_semantic(raw: &[u8], budget: &mut Budget) -> Result<String> {
    match std::str::from_utf8(raw) {
        Ok(text) => {
            let upper_len: usize = text
                .chars()
                .flat_map(char::to_uppercase)
                .map(char::len_utf8)
                .sum();
            if upper_len > 0 {
                budget.string_of(upper_len)?;
            }
            Ok(text.to_uppercase())
        }
        Err(_) => {
            let bound = raw.len().saturating_mul(3);
            if bound > 0 {
                budget.string_of(bound)?;
            }
            Ok(String::from_utf8_lossy(raw).to_uppercase())
        }
    }
}

fn field_from_kv3(field: &Value, budget: &mut Budget) -> Result<Field> {
    let raw = match field.get("m_pSemanticName").map(Value::unflagged) {
        Some(Value::String(name)) => name.as_bytes(),
        Some(Value::Blob(bytes)) => {
            let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
            &bytes[..end]
        }
        _ => return Err(malformed("mesh buffer", "a field without a semantic")),
    };
    let semantic = uppercase_semantic(raw, budget)?;
    let u32_field = |key: &str| field.get(key).and_then(Value::as_u64).unwrap_or(0) as u32;
    let offset = match field.get("m_nOffset") {
        None => 0,
        Some(v) => v
            .as_usize()
            .ok_or_else(|| malformed("mesh buffer", "a field offset out of range"))?,
    };
    Ok(Field {
        semantic,
        index: u32_field("m_nSemanticIndex"),
        format: u32_field("m_Format"),
        offset,
    })
}

/// Checks that `count` fixed-size records of `stride` bytes starting at `at` fit within `block`.
fn checked_table_span(block: &[u8], at: usize, count: usize, stride: usize) -> Result<()> {
    if count == 0 {
        return Ok(());
    }
    let len = count
        .checked_mul(stride)
        .ok_or_else(|| malformed("VBIB", format!("{count} entries overflow")))?;
    at.checked_add(len)
        .filter(|&end| end <= block.len())
        .ok_or_else(|| {
            malformed(
                "VBIB",
                format!("table at {at}+{len} past end ({})", block.len()),
            )
        })?;
    Ok(())
}

/// The vertex and index buffers of a binary `VBIB` (or `MBUF`) block, their metadata and decoded
/// bytes charged to `budget`.
pub(crate) fn from_vbib(block: &[u8], budget: &mut Budget) -> Result<(Vec<Buffer>, Vec<Buffer>)> {
    let mut c = Cursor::new(block, "VBIB");
    let vertex_at = c.offset32()?;
    let vertex_count = c.u32()? as usize;
    let index_at = c.offset32()?;
    let index_count = c.u32()? as usize;
    let mut list = |at: usize, count: usize, vertex: bool| -> Result<Vec<Buffer>> {
        checked_table_span(block, at, count, 24)?;
        budget.slots::<Buffer>(count)?;
        let mut buffers = Vec::with_capacity(count);
        for i in 0..count {
            buffers.push(binary_buffer(block, at + i * 24, vertex, budget)?);
        }
        Ok(buffers)
    };
    let vertices = list(vertex_at, vertex_count, true)?;
    Ok((vertices, list(index_at, index_count, false)?))
}

/// A cursor at `at` of `block`.
fn seek(block: &[u8], at: usize) -> Result<Cursor<'_>> {
    let mut c = Cursor::new(block, "VBIB");
    c.take(at)?;
    Ok(c)
}

/// One 24-byte buffer header: count, stride and flags, then (offset, count) of its fields and
/// (offset, size) of its data, each offset counted from its own field.
fn binary_buffer(block: &[u8], at: usize, vertex: bool, budget: &mut Budget) -> Result<Buffer> {
    let mut c = seek(block, at)?;
    let count = c.u32()? as usize;
    let size = c.u32()?;
    let fields_at = c.offset32()?;
    let field_count = c.u32()? as usize;
    let data_at = c.offset32()?;
    let stored = c.u32()? as usize;
    let stride = (size & STRIDE_MASK) as usize;
    checked_table_span(block, fields_at, field_count, 56)?;
    budget.slots::<Field>(field_count)?;
    let mut fields = Vec::with_capacity(field_count);
    for i in 0..field_count {
        fields.push(binary_field(block, fields_at + i * 56, budget)?);
    }
    let stored = seek(block, data_at)?.take(stored)?;
    let compressed = count.saturating_mul(stride) > stored.len();
    let packing = Packing {
        meshopt: compressed && size & FLAG_NOT_MESHOPT == 0,
        zstd: compressed && size & FLAG_ZSTD != 0,
    };
    let data = decode(
        stored,
        (count, stride),
        vertex,
        field_count != 0,
        packing,
        budget,
    )?;
    Ok(Buffer {
        count,
        stride,
        fields,
        data,
    })
}

/// A 56-byte field: a 32-byte name, semantic index, format, offset, then slot data.
fn binary_field(block: &[u8], at: usize, budget: &mut Budget) -> Result<Field> {
    let mut c = seek(block, at)?;
    let name = c.take(32)?;
    let end = name.iter().position(|&b| b == 0).unwrap_or(32);
    let semantic = uppercase_semantic(&name[..end], budget)?;
    Ok(Field {
        semantic,
        index: c.u32()?,
        format: c.u32()?,
        offset: c.u32()? as usize,
    })
}

impl Buffer {
    /// The bytes of attribute `field` of every vertex, `width` bytes each.
    fn column<'a>(&'a self, field: &Field, width: usize) -> Result<impl Iterator<Item = &'a [u8]>> {
        let end = field.offset.checked_add(width);
        let extent = self.count.checked_mul(self.stride);
        if end.is_none_or(|end| end > self.stride)
            || extent.is_none_or(|extent| extent > self.data.len())
        {
            return Err(malformed(
                "mesh buffer",
                format!("{} runs past its vertex", field.semantic),
            ));
        }
        let offset = field.offset;
        Ok(self
            .data
            .chunks_exact(self.stride)
            .take(self.count)
            .map(move |vertex| &vertex[offset..offset + width]))
    }

    /// The attribute `semantic` (upper case) of index `index`, if the buffer has it.
    pub fn field(&self, semantic: &str, index: u32) -> Option<&Field> {
        self.fields
            .iter()
            .find(|f| f.semantic == semantic && f.index == index)
    }

    /// Up to four float components of `field` (unused ones 0), whatever its format.
    pub fn floats(&self, field: &Field) -> Result<Vec<[f32; 4]>> {
        let (width, read): (usize, Read<[f32; 4]>) = match field.format {
            R32G32B32A32_FLOAT => (16, |b| {
                [f32_at(b, 0), f32_at(b, 4), f32_at(b, 8), f32_at(b, 12)]
            }),
            R32G32B32_FLOAT => (12, |b| [f32_at(b, 0), f32_at(b, 4), f32_at(b, 8), 0.0]),
            R32G32_FLOAT => (8, |b| [f32_at(b, 0), f32_at(b, 4), 0.0, 0.0]),
            R16G16B16A16_FLOAT => (8, |b| {
                [half_at(b, 0), half_at(b, 2), half_at(b, 4), half_at(b, 6)]
            }),
            R16G16_FLOAT => (4, |b| [half_at(b, 0), half_at(b, 2), 0.0, 0.0]),
            R16G16_UNORM => (4, |b| {
                [
                    u16_at(b, 0) as f32 / 65535.0,
                    u16_at(b, 2) as f32 / 65535.0,
                    0.0,
                    0.0,
                ]
            }),
            R16G16_SNORM => (4, |b| {
                [
                    u16_at(b, 0) as i16 as f32 / 32767.0,
                    u16_at(b, 2) as i16 as f32 / 32767.0,
                    0.0,
                    0.0,
                ]
            }),
            R8G8B8A8_UNORM => (4, |b| std::array::from_fn(|i| f32::from(b[i]) / 255.0)),
            R32_FLOAT => (4, |b| [f32_at(b, 0), 0.0, 0.0, 0.0]),
            other => {
                return Err(malformed(
                    "mesh buffer",
                    format!("{} format {other}", field.semantic),
                ));
            }
        };
        Ok(self.column(field, width)?.map(read).collect())
    }

    /// Normals and tangents (w = bitangent sign), unpacked from the two compressed forms or read
    /// as plain floats (then without tangents).
    pub fn normals_tangents(&self, field: &Field) -> Result<NormalsTangents> {
        match field.format {
            R32G32B32_FLOAT => {
                let normals = self
                    .floats(field)?
                    .into_iter()
                    .map(|v| [v[0], v[1], v[2]])
                    .collect();
                Ok((normals, None))
            }
            R32_UINT => {
                let (normals, tangents) = self
                    .column(field, 4)?
                    .map(|b| unpack_frame(u32_at(b, 0)))
                    .unzip();
                Ok((normals, Some(tangents)))
            }
            R8G8B8A8_UNORM => {
                let (normals, tangents) = self
                    .column(field, 4)?
                    .map(|b| (unpack_normal(b[0], b[1]), unpack_tangent(b[2], b[3])))
                    .unzip();
                Ok((normals, Some(tangents)))
            }
            other => Err(malformed("mesh buffer", format!("NORMAL format {other}"))),
        }
    }

    /// Four bone indices per vertex (into the mesh's remapping table).
    pub fn joints(&self, field: &Field) -> Result<Vec<[u16; 4]>> {
        let (width, read): (usize, Read<[u16; 4]>) = match field.format {
            R8G8B8A8_UINT => (4, |b| [b[0].into(), b[1].into(), b[2].into(), b[3].into()]),
            R16G16B16A16_SINT => (8, |b| {
                [u16_at(b, 0), u16_at(b, 2), u16_at(b, 4), u16_at(b, 6)]
            }),
            // Two bones: the second repeats in the unused slots, as Valve's reader does.
            R16G16_SINT => (4, |b| {
                [u16_at(b, 0), u16_at(b, 2), u16_at(b, 2), u16_at(b, 2)]
            }),
            other => {
                return Err(malformed(
                    "mesh buffer",
                    format!("BLENDINDICES format {other}"),
                ));
            }
        };
        Ok(self.column(field, width)?.map(read).collect())
    }

    /// Source 2 packs eight joints into the four nominally 16-bit or 32-bit components.
    pub(crate) fn wide_joints(&self, field: &Field) -> Result<impl Iterator<Item = [u16; 8]>> {
        let (width, read): (usize, Read<[u16; 8]>) = match field.format {
            R16G16B16A16_UINT => (8, |b| std::array::from_fn(|i| b[i].into())),
            R32G32B32A32_SINT => (16, |b| std::array::from_fn(|i| u16_at(b, i * 2))),
            other => {
                return Err(malformed(
                    "mesh buffer",
                    format!("BLENDINDICES format {other}"),
                ));
            }
        };
        Ok(self.column(field, width)?.map(read))
    }

    /// Eight byte weights in a Source 2 blend-weight field.
    pub(crate) fn wide_weights(&self, field: &Field) -> Result<impl Iterator<Item = [f32; 8]>> {
        if field.format != R16G16B16A16_UNORM {
            return Err(malformed(
                "mesh buffer",
                format!("BLENDWEIGHT format {}", field.format),
            ));
        }
        Ok(self
            .column(field, 8)?
            .map(|b| std::array::from_fn(|i| f32::from(b[i]) / 255.0)))
    }

    /// The indices of an index buffer (2 or 4 bytes each).
    pub fn indices(&self) -> Result<Vec<u32>> {
        let read: fn(&[u8]) -> u32 = match self.stride {
            2 => |b| u16_at(b, 0).into(),
            4 => |b| u32_at(b, 0),
            other => return Err(malformed("mesh buffer", format!("{other}-byte indices"))),
        };
        if self
            .count
            .checked_mul(self.stride)
            .is_none_or(|len| len > self.data.len())
        {
            return Err(malformed("mesh buffer", "index data too short"));
        }
        Ok(self
            .data
            .chunks_exact(self.stride)
            .take(self.count)
            .map(read)
            .collect())
    }
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn f32_at(b: &[u8], at: usize) -> f32 {
    f32::from_bits(u32_at(b, at))
}

fn half_at(b: &[u8], at: usize) -> f32 {
    half_to_f32(u16_at(b, at))
}

/// The first compressed form: an octahedral-like normal in two bytes.
fn unpack_normal(x: u8, y: u8) -> [f32; 3] {
    let (mut x, mut y) = (f32::from(x) - 128.0, f32::from(y) - 128.0);
    let z_neg = if x < 0.0 { 1.0 } else { 0.0 };
    let t_neg = if y < 0.0 { 1.0 } else { 0.0 };
    let (z_sign, t_sign) = (1.0 - 2.0 * z_neg, 1.0 - 2.0 * t_neg);
    x = x * z_sign - z_neg - 64.0;
    y = y * t_sign - t_neg - 64.0;
    let x_neg = if x < 0.0 { 1.0 } else { 0.0 };
    let y_neg = if y < 0.0 { 1.0 } else { 0.0 };
    let (x_sign, y_sign) = (1.0 - 2.0 * x_neg, 1.0 - 2.0 * y_neg);
    x = (x * x_sign - x_neg) / 63.0;
    y = (y * y_sign - y_neg) / 63.0;
    let z = 1.0 - x - y;
    let inv = 1.0 / (x * x + y * y + z * z).sqrt();
    [x * inv * x_sign, y * inv * y_sign, z * inv * z_sign]
}

fn unpack_tangent(x: u8, y: u8) -> [f32; 4] {
    let [a, b, c] = unpack_normal(x, y);
    [a, b, c, if y < 128 { -1.0 } else { 1.0 }]
}

/// The second compressed form: a 32-bit tangent frame (10+10 bits of normal, 11 bits of
/// tangent angle around it, 1 bit of bitangent sign).
fn unpack_frame(packed: u32) -> ([f32; 3], [f32; 4]) {
    let sign = if packed & 1 == 0 { -1.0 } else { 1.0 };
    let angle = ((packed >> 1) & 0x7FF) as f32 / 2047.0 * std::f32::consts::TAU;
    let x = ((packed >> 12) & 0x3FF) as f32 / 1023.0 * 2.0 - 1.0;
    let y = ((packed >> 22) & 0x3FF) as f32 / 1023.0 * 2.0 - 1.0;
    let z = 1.0 - x.abs() - y.abs();
    let fold = (-z).clamp(0.0, 1.0);
    let x = x + if x >= 0.0 { -fold } else { fold };
    let y = y + if y >= 0.0 { -fold } else { fold };
    let n = normalize([x, y, z]);
    let t_sign = if n[2] >= 0.0 { 1.0 } else { -1.0 };
    let rcp = 1.0 / (t_sign + n[2]);
    let base = [
        -t_sign * (n[0] * n[0]) * rcp + 1.0,
        -t_sign * ((n[0] * n[1]) * rcp),
        -t_sign * n[0],
    ];
    let cross = [
        n[1] * base[2] - n[2] * base[1],
        n[2] * base[0] - n[0] * base[2],
        n[0] * base[1] - n[1] * base[0],
    ];
    let (s, c) = angle.sin_cos();
    let t = [0, 1, 2].map(|i| base[i] * c + cross[i] * s);
    (n, [t[0], t[1], t[2], sign])
}

pub(crate) fn normalize(v: [f32; 3]) -> [f32; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len > 0.0 { v.map(|c| c / len) } else { v }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vertex_half_floats_preserve_nan_payloads_and_signed_zero() {
        let buffer = Buffer {
            count: 1,
            stride: 8,
            fields: vec![Field {
                semantic: "TEXCOORD".into(),
                index: 0,
                format: R16G16B16A16_FLOAT,
                offset: 0,
            }],
            data: [0x7c01u16, 0xfe55, 0x8000, 0x0001]
                .into_iter()
                .flat_map(u16::to_le_bytes)
                .collect(),
        };
        let values = buffer.floats(&buffer.fields[0]).unwrap();
        assert_eq!(
            values[0].map(f32::to_bits),
            [0x7f80_2000, 0xffca_a000, 0x8000_0000, 0x3380_0000]
        );
    }

    fn shared_layout_vbib(buffer_count: u32) -> Vec<u8> {
        let mut block = Vec::new();
        let headers_at = 16u32;
        let fields_at = headers_at + buffer_count * 24;
        block.extend_from_slice(&headers_at.to_le_bytes());
        block.extend_from_slice(&buffer_count.to_le_bytes());
        block.extend_from_slice(&0u32.to_le_bytes());
        block.extend_from_slice(&0u32.to_le_bytes());
        for _ in 0..buffer_count {
            block.extend_from_slice(&0u32.to_le_bytes()); // count = 0
            block.extend_from_slice(&0u32.to_le_bytes()); // size/stride = 0
            let fields_rel = fields_at - block.len() as u32;
            block.extend_from_slice(&fields_rel.to_le_bytes());
            block.extend_from_slice(&1u32.to_le_bytes()); // 1 field
            block.extend_from_slice(&0u32.to_le_bytes()); // data_at
            block.extend_from_slice(&0u32.to_le_bytes()); // stored = 0
        }
        let mut name = [0u8; 32];
        name[..8].copy_from_slice(b"POSITION");
        block.extend_from_slice(&name);
        block.extend_from_slice(&0u32.to_le_bytes());
        block.extend_from_slice(&R32G32B32_FLOAT.to_le_bytes());
        block.extend_from_slice(&0u32.to_le_bytes());
        block.extend_from_slice(&[0u8; 12]);
        block
    }

    #[test]
    fn binary_vbib_shared_layout_metadata_charges_budget() {
        let one_copy = size_of::<Buffer>() + size_of::<Field>() + "POSITION".len() + 16;
        let mut ok_budget = Budget::new(one_copy);
        let (verts, _) = from_vbib(&shared_layout_vbib(1), &mut ok_budget).unwrap();
        assert_eq!(verts.len(), 1);
        assert!(ok_budget.spent() > 0, "metadata must charge the budget");

        let two_bufs = shared_layout_vbib(2);
        let mut tight = Budget::new(one_copy);
        assert!(
            from_vbib(&two_bufs, &mut tight).is_err(),
            "second aliased layout copy must exceed budget for one copy"
        );
    }

    #[test]
    fn ctrl_zero_element_buffer_metadata_charges_budget() {
        let mut raw = 28u32.to_le_bytes().to_vec();
        raw.extend_from_slice(&12u16.to_le_bytes());
        raw.extend_from_slice(&0u16.to_le_bytes());
        raw.extend_from_slice(&8u32.to_le_bytes());
        raw.extend_from_slice(&1u32.to_le_bytes());
        raw.extend_from_slice(b"DATA");
        raw.extend_from_slice(&8u32.to_le_bytes());
        raw.extend_from_slice(&0u32.to_le_bytes());
        let resource = Resource::parse(&raw).unwrap();
        let mut field = kv3::Object::new();
        field.insert("m_pSemanticName", Value::String("POSITION".into()));
        let mut desc = kv3::Object::new();
        desc.insert("m_nElementCount", Value::Int(0));
        desc.insert("m_nElementSizeInBytes", Value::Int(0));
        desc.insert("m_nBlockIndex", Value::Int(0));
        desc.insert(
            "m_inputLayoutFields",
            Value::Array(vec![Value::Object(field)]),
        );
        let desc = Value::Object(desc);
        assert!(
            from_ctrl(&resource, &desc, true, &mut Budget::new(0)).is_err(),
            "zero-byte budget must refuse CTRL field metadata allocation"
        );
        let mut generous = Budget::new(1024);
        let buf = from_ctrl(&resource, &desc, true, &mut generous).unwrap();
        assert_eq!(buf.fields.len(), 1);
        assert!(generous.spent() > 0, "CTRL metadata must charge the budget");
    }

    #[test]
    fn ctrl_blob_semantic_stops_at_first_nul() {
        let mut field = kv3::Object::new();
        field.insert(
            "m_pSemanticName",
            Value::Blob(b"position\0\xfe\xff\0\0".to_vec()),
        );
        let parsed = field_from_kv3(&Value::Object(field), &mut Budget::new(1024)).unwrap();
        assert_eq!(parsed.semantic, "POSITION");
    }

    #[test]
    fn r32_float_scalar_attribute_decodes_one_component() {
        let field = Field {
            semantic: "TEXCOORD".into(),
            index: 2,
            format: 41,
            offset: 0,
        };
        let mut data = Vec::new();
        data.extend_from_slice(&0.25f32.to_le_bytes());
        data.extend_from_slice(&(-1.5f32).to_le_bytes());
        let buffer = Buffer {
            count: 2,
            stride: 4,
            fields: vec![field.clone()],
            data,
        };
        assert_eq!(components(41), Some(1));
        assert_eq!(
            buffer.floats(&field).unwrap(),
            vec![[0.25, 0.0, 0.0, 0.0], [-1.5, 0.0, 0.0, 0.0]]
        );
    }
}
