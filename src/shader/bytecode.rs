use std::borrow::Cow;
use std::ops::Range;

use crate::Budget;
use crate::bytes::Cursor;
use crate::error::Result;
use crate::kv3::{Value, zstd_exact};
use ruzstd::decoding::Dictionary;

use super::{array, invalid, length};

// A block can contain many deduplicated modules. The size is checked even for an uncompressed
// block so callers can bound processing work alongside the allocation budget.
const MAX_BLOCK_BYTES: usize = 64 << 20;
const MAX_DICTIONARY_BYTES: usize = 256 << 10;

/// A selected bytecode entry in a shared, possibly compressed, bytecode group.
#[derive(Clone, Debug)]
pub struct Bytecode<'a> {
    /// The 16-byte module hash stored in the shader index.
    pub hash: [u8; 16],
    header: BlockHeader<'a>,
    range: Range<usize>,
}

#[derive(Clone, Copy, Debug)]
struct BlockHeader<'a> {
    compression: i32,
    expanded: usize,
    payload: &'a [u8],
}

/// A complete bytecode group with the selected entry's range.
pub struct DecodedBytecode<'a> {
    block: Cow<'a, [u8]>,
    range: Range<usize>,
}

/// Vulkan module and its versioned container metadata.
pub struct Spirv<'a> {
    /// The Vulkan entry envelope version.
    pub version: u32,
    /// The little-endian SPIR-V module, starting at its magic word.
    pub bytes: &'a [u8],
    /// Packed vertex attribute semantics by input location, when supplied.
    pub vertex_attributes: &'a [u8],
    /// The remaining Vulkan entry metadata.
    pub metadata: &'a [u8],
}

impl<'a> Bytecode<'a> {
    pub(super) fn select(
        stream: &'a [u8],
        groups: &[Value],
        record: &Value,
        index: &Value,
    ) -> Result<Option<Self>> {
        if index.as_i64() == Some(-1) {
            return Ok(None);
        }
        let index = index
            .as_usize()
            .ok_or_else(|| invalid("invalid bytecode entry index"))?;
        let group = length(record, "m_nByteCodeDataIdx")?;
        let desc = groups
            .get(group)
            .ok_or_else(|| invalid(format!("missing bytecode block {group}")))?;
        let offset = length(desc, "m_nOffs")?;
        let size = length(desc, "m_nSize")?;
        let block = offset
            .checked_add(size)
            .and_then(|end| stream.get(offset..end))
            .ok_or_else(|| {
                invalid(format!(
                    "bytecode block {group} is outside the resource stream"
                ))
            })?;
        let header = BlockHeader::parse(block)?;
        let offsets = array(desc, "m_offs")?;
        let hashes = array(desc, "m_hash")?;
        if offsets.len().checked_sub(1) != Some(hashes.len()) {
            return Err(invalid(format!(
                "bytecode block {group} has mismatched hashes and entry offsets"
            )));
        }
        let hash = hashes
            .get(index)
            .ok_or_else(|| invalid(format!("missing bytecode entry {index}")))?;
        let start = offsets
            .get(index)
            .and_then(Value::as_usize)
            .ok_or_else(|| invalid(format!("invalid start of bytecode entry {index}")))?;
        let end = offsets
            .get(index + 1)
            .and_then(Value::as_usize)
            .ok_or_else(|| invalid(format!("invalid end of bytecode entry {index}")))?;
        if start > end || end > header.expanded {
            return Err(invalid(format!(
                "bytecode entry {index} range {start}..{end} exceeds the {}-byte block",
                header.expanded
            )));
        }
        Ok(Some(Self {
            hash: read_hash(hash)?,
            header,
            range: start..end,
        }))
    }

    /// The Zstandard dictionary ID advertised by the group, when one is required.
    pub fn dictionary_id(&self) -> Result<Option<u32>> {
        match self.header.compression {
            -3 | -5 => frame_dictionary_id(self.header.payload).map(Some),
            _ => Ok(None),
        }
    }

    /// Decodes only this group's bytes. A dictionary-bearing group needs its original
    /// Zstandard dictionary. Dictionary bytes also count against the allocation budget.
    pub fn decode(
        &self,
        dictionary: Option<&[u8]>,
        budget: &mut Budget,
    ) -> Result<DecodedBytecode<'a>> {
        let payload = self.header.payload;
        let len = self.header.expanded;
        let block = match self.header.compression {
            -1 => Cow::Borrowed(payload),
            -2 | -3 | -5 => {
                let dictionary = self
                    .dictionary_id()?
                    .map(|id| read_dictionary(id, dictionary, budget))
                    .transpose()?;
                Cow::Owned(zstd_exact(payload, len, budget, dictionary, "VCS zstd")?)
            }
            -4 => Cow::Owned(decompress_lz4(payload, len, budget)?),
            other => return Err(invalid(format!("unsupported bytecode compression {other}"))),
        };
        Ok(DecodedBytecode {
            block,
            range: self.range.clone(),
        })
    }
}

impl BlockHeader<'_> {
    fn parse(bytes: &[u8]) -> Result<BlockHeader<'_>> {
        let mut cursor = Cursor::new(bytes, "VCS bytecode block");
        let compression = cursor.i32()?;
        let expanded = cursor.len32()?;
        let stored = cursor.len32()?;
        if expanded > MAX_BLOCK_BYTES || stored > MAX_BLOCK_BYTES {
            return Err(invalid(format!(
                "bytecode block size {stored} -> {expanded} exceeds {MAX_BLOCK_BYTES} bytes"
            )));
        }
        let payload = cursor.take(stored)?;
        if cursor.remaining() != 0 {
            return Err(invalid(
                "bytecode block has bytes after its declared payload",
            ));
        }
        if compression == -1 && stored != expanded {
            return Err(invalid(
                "uncompressed bytecode block has different stored and expanded sizes",
            ));
        }
        Ok(BlockHeader {
            compression,
            expanded,
            payload,
        })
    }
}

impl DecodedBytecode<'_> {
    /// The entry as stored in the decompressed group, including any platform envelope.
    pub fn bytes(&self) -> &[u8] {
        &self.block[self.range.clone()]
    }

    /// Opens the Vulkan entry and checks the SPIR-V header. This does not validate GPU code.
    pub fn spirv(&self) -> Result<Spirv<'_>> {
        let mut reader = Cursor::new(self.bytes(), "VCS Vulkan entry");
        let version = reader.u32()?;
        if !(2..=6).contains(&version) {
            return Err(invalid(format!(
                "unsupported Vulkan entry version {version}"
            )));
        }
        let size = reader.len32()?;
        let bytes = reader.take(size)?;
        if size < 20 || size % 4 != 0 || !bytes.starts_with(&0x0723_0203u32.to_le_bytes()) {
            return Err(invalid("invalid SPIR-V module header or length"));
        }
        let vertex_attributes = if reader.remaining() == 0 {
            &[][..]
        } else {
            let count = reader.len32()?;
            reader.take(count)?
        };
        Ok(Spirv {
            version,
            bytes,
            vertex_attributes,
            metadata: reader.rest(),
        })
    }
}

fn read_hash(data: &Value) -> Result<[u8; 16]> {
    if let Some(bytes) = data.get("m_nHashChar").and_then(Value::as_blob) {
        return bytes
            .try_into()
            .map_err(|_| invalid("bytecode entry hash is not 16 bytes"));
    }
    let bytes = array(data, "m_nHashChar")?;
    let mut hash = [0; 16];
    if bytes.len() != hash.len() {
        return Err(invalid("bytecode entry hash is not 16 bytes"));
    }
    for (target, value) in hash.iter_mut().zip(bytes) {
        *target = value
            .as_u64()
            .and_then(|byte| u8::try_from(byte).ok())
            .ok_or_else(|| invalid("bytecode entry hash contains a non-byte value"))?;
    }
    Ok(hash)
}

fn frame_dictionary_id(frame: &[u8]) -> Result<u32> {
    let mut cursor = Cursor::new(frame, "VCS zstd");
    if cursor.array::<4>()? != [0x28, 0xb5, 0x2f, 0xfd] {
        return Err(invalid(
            "dictionary-compressed bytecode is not a Zstandard frame",
        ));
    }
    let descriptor = cursor.u8()?;
    if descriptor & 0x20 == 0 {
        cursor.u8()?; // Window descriptor precedes the dictionary ID.
    }
    let id = match descriptor & 3 {
        1 => u32::from(cursor.u8()?),
        2 => u32::from(cursor.u16()?),
        3 => cursor.u32()?,
        _ => 0,
    };
    if id == 0 {
        return Err(invalid(
            "dictionary-compressed bytecode has no dictionary ID",
        ));
    }
    Ok(id)
}

fn read_dictionary(id: u32, bytes: Option<&[u8]>, budget: &Budget) -> Result<Dictionary> {
    let bytes =
        bytes.ok_or_else(|| invalid(format!("bytecode requires Zstandard dictionary {id:08x}")))?;
    if bytes.len() > MAX_DICTIONARY_BYTES {
        return Err(invalid(format!(
            "Zstandard dictionary exceeds {MAX_DICTIONARY_BYTES} bytes"
        )));
    }
    budget.check_peak(bytes.len() + (1 << 20))?;
    let dictionary = Dictionary::decode_dict(bytes)
        .map_err(|error| invalid(format!("invalid Zstandard dictionary: {error}")))?;
    if dictionary.id != id {
        return Err(invalid(format!(
            "bytecode requires Zstandard dictionary {id:08x}, got {:08x}",
            dictionary.id
        )));
    }
    if dictionary
        .offset_hist
        .iter()
        .any(|&offset| offset == 0 || offset as usize > dictionary.dict_content.len())
    {
        return Err(invalid("Zstandard dictionary has invalid repeat offsets"));
    }
    Ok(dictionary)
}

fn decompress_lz4(payload: &[u8], len: usize, budget: &mut Budget) -> Result<Vec<u8>> {
    if len > payload.len().saturating_mul(255) {
        return Err(invalid(format!(
            "{} LZ4 bytes cannot expand to {len}",
            payload.len()
        )));
    }
    budget.charge(len)?;
    let mut decoded = vec![0; len];
    let actual = lz4_flex::block::decompress_into(payload, &mut decoded)
        .map_err(|error| invalid(format!("invalid LZ4 bytecode block: {error}")))?;
    if actual != len {
        return Err(invalid(format!(
            "LZ4 produced {actual} bytes, expected {len}"
        )));
    }
    Ok(decoded)
}
