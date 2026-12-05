use crate::budget::Budget;
use crate::bytes::Cursor;
use crate::error::{Result, malformed};
use crate::kv3::{self, Value};
use crate::ntro;

mod choreo;
mod manifest;

fn parse_kv3_block(bytes: &[u8], budget: &mut Budget) -> Option<Result<kv3::Document>> {
    if kv3::is_kv3(bytes) {
        Some(kv3::decode_in(bytes, budget))
    } else if kv3::is_text(bytes) {
        Some(kv3::parse_text_in(bytes, budget))
    } else {
        None
    }
}

/// The only header version of compiled Source 2 resources (`*_c` files).
const HEADER_VERSION: u16 = 12;
const HEADER_LEN: usize = 16;
const BLOCK_ENTRY_LEN: usize = 12;

/// A compiled Source 2 resource (`.vmdl_c`, `.vmat_c`, `.vtex_c`, ...): a header and a table of
/// typed blocks (`RERL`, `REDI`/`RED2`, `NTRO`, `DATA`, `CTRL`, `MBUF`, `VBIB`, `ANIM`, `AGRP`,
/// `ASEQ`, `MRPH`, `PHYS`, ...). Borrows the file's bytes.
pub struct Resource<'a> {
    bytes: &'a [u8],
    file_size: u32,
    version: u16,
    blocks: Vec<Block>,
}

/// A block of a [`Resource`]: its four-character type and where its bytes are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Block {
    /// The block's type (`DATA`, `CTRL`, ...).
    pub kind: [u8; 4],
    /// Where its bytes start in the file.
    pub offset: u32,
    /// How many bytes it has.
    pub size: u32,
}

/// A file named in a resource's `RERL` block (its external references).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalRef {
    /// The reference's 64-bit id.
    pub id: u64,
    /// The referenced file's path.
    pub name: String,
}

impl<'a> Resource<'a> {
    /// Reads the header and block table of a compiled file; a body end beyond EOF, a table
    /// crossing the declared body end, or a block extending into the trailing stream is an error.
    pub fn parse(bytes: &'a [u8]) -> Result<Self> {
        Self::parse_in(bytes, &mut Budget::named("resource block table"))
    }

    pub(crate) fn parse_in(bytes: &'a [u8], budget: &mut Budget) -> Result<Self> {
        let mut c = Cursor::new(bytes, "resource header");
        let file_size = c.u32()?;
        let header_version = c.u16()?;
        if header_version != HEADER_VERSION {
            return Err(malformed(
                "resource header",
                format!("header version {header_version}, not {HEADER_VERSION}"),
            ));
        }
        let version = c.u16()?;
        let table_at = c.offset32()?;
        let count = c.u32()? as usize;
        let body_len = usize::try_from(file_size)
            .ok()
            .filter(|&len| (HEADER_LEN..=bytes.len()).contains(&len))
            .ok_or_else(|| {
                malformed(
                    "resource header",
                    format!("body size {file_size} out of range ({})", bytes.len()),
                )
            })?;
        let body = &bytes[..body_len];
        let table_len = count
            .checked_mul(BLOCK_ENTRY_LEN)
            .ok_or_else(|| malformed("resource header", format!("{count} blocks")))?;
        table_at
            .checked_add(table_len)
            .filter(|&end| end <= body.len())
            .ok_or_else(|| {
                malformed(
                    "resource block table",
                    format!(
                        "table at {table_at}+{table_len} past body end ({})",
                        body.len()
                    ),
                )
            })?;
        budget.slots::<Block>(count)?;
        let blocks = parse_blocks(body, table_at, count)?;
        Ok(Self {
            bytes,
            file_size,
            version,
            blocks,
        })
    }

    fn body(&self) -> &'a [u8] {
        &self.bytes[..self.file_size as usize]
    }

    /// The resource type's own version (the header's second field).
    pub fn version(&self) -> u16 {
        self.version
    }

    /// The size the header gives; textures and sounds keep streamed data after it.
    pub fn file_size(&self) -> u32 {
        self.file_size
    }

    /// The blocks in file order.
    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    /// The bytes of `block`, or an error if `block` falls outside this resource's body.
    pub fn bytes(&self, block: &Block) -> Result<&'a [u8]> {
        let body = self.body();
        let start = usize::try_from(block.offset).ok();
        let end = start.and_then(|s| s.checked_add(usize::try_from(block.size).ok()?));
        start
            .zip(end)
            .and_then(|(s, e)| body.get(s..e))
            .ok_or_else(|| {
                malformed(
                    "resource block",
                    format!(
                        "block {} at {}+{} outside body ({})",
                        kind_name(&block.kind),
                        block.offset,
                        block.size,
                        body.len()
                    ),
                )
            })
    }

    /// The bytes of the first block of `kind`.
    pub fn block(&self, kind: &[u8; 4]) -> Option<&'a [u8]> {
        self.blocks
            .iter()
            .find(|b| &b.kind == kind)
            .and_then(|b| self.bytes(b).ok())
    }

    /// The bytes after the header's file size (texture mips, sound samples).
    pub fn trailing(&self) -> &'a [u8] {
        &self.bytes[self.file_size as usize..]
    }

    /// The first block of `kind`. `None` means the block is absent. A present block returns
    /// either its decoded KV3 document or the reason it could not be decoded.
    /// For a `DATA` block that can use either KV3 or NTRO, use [`Resource::data`].
    pub fn kv3(&self, kind: &[u8; 4]) -> Option<Result<kv3::Document>> {
        self.kv3_in(kind, &mut Budget::named("KV3"))
    }

    /// [`Resource::kv3`], decoded within `budget`.
    pub fn kv3_in(&self, kind: &[u8; 4], budget: &mut Budget) -> Option<Result<kv3::Document>> {
        let bytes = self.block(kind)?;
        Some(parse_kv3_block(bytes, budget).unwrap_or_else(|| {
            Err(malformed(
                "resource KV3",
                format!("{} block has an unsupported encoding", kind_name(kind)),
            ))
        }))
    }

    /// Every block of `kind` as KV3, in file order: a model with several embedded meshes has one
    /// `MDAT` for each. A block with an unsupported encoding is an error in its place.
    pub fn kv3_blocks_in(&self, kind: &[u8; 4], budget: &mut Budget) -> Vec<Result<kv3::Document>> {
        self.blocks
            .iter()
            .filter(|block| &block.kind == kind)
            .map(|block| {
                let bytes = self.bytes(block)?;
                parse_kv3_block(bytes, budget).unwrap_or_else(|| {
                    Err(malformed(
                        "resource KV3",
                        format!("{} block has an unsupported encoding", kind_name(kind)),
                    ))
                })
            })
            .collect()
    }

    /// The `DATA` block as a tree: binary or text KV3, an `NTRO`-described struct, or a
    /// version-one resource manifest or choreography list. `None` when a tree encoding is unavailable.
    pub fn data(&self) -> Option<Result<Value>> {
        self.data_in(&mut Budget::named("DATA"))
    }

    /// [`Resource::data`], decoded within `budget`.
    pub fn data_in(&self, budget: &mut Budget) -> Option<Result<Value>> {
        let data = self.blocks.iter().find(|b| &b.kind == b"DATA")?;
        let bytes = self.bytes(data).ok()?;
        if let Some(data) = parse_kv3_block(bytes, budget) {
            return Some(data.map(|doc| doc.root));
        }
        if let Some(ntro) = self.blocks.iter().find(|b| &b.kind == b"NTRO") {
            return Some(self.external_refs_in(budget).and_then(|refs| {
                budget.slots::<(u64, String)>(refs.len().saturating_mul(2))?;
                let names = refs.into_iter().map(|r| (r.id, r.name)).collect();
                ntro::read(
                    self.body(),
                    ntro.offset as usize,
                    data.offset as usize,
                    &names,
                    budget,
                )
            }));
        }
        // These version-one formats begin with a field-relative table offset.
        let offset = u32::from_le_bytes(*bytes.first_chunk::<4>()?) as usize;
        if self.version != 1 || !(8..=bytes.len()).contains(&offset) {
            return None;
        }
        match self.binary_data_kind(budget) {
            Ok(Some(BinaryData::Choreography)) => Some(choreo::read(bytes, budget)),
            Ok(Some(BinaryData::Manifest)) => Some(manifest::read(bytes, budget)),
            Ok(None) => None,
            Err(error) => Some(Err(error)),
        }
    }

    fn binary_data_kind(&self, budget: &mut Budget) -> Result<Option<BinaryData>> {
        if let Some(redi) = self.block(b"REDI") {
            let mut c = Cursor::at(redi, 24, "REDI")?; // Fourth table: special dependencies.
            let start = c.offset32()?;
            let count = c.len32()?;
            if count == 0 {
                return Ok(None);
            }
            if count > redi.len().saturating_sub(start) / 16 {
                return Err(malformed("REDI", "special dependency table outside block"));
            }
            let mut row = Cursor::at(redi, start, "REDI")?;
            for _ in 0..count {
                budget.charge(16)?;
                row.take(4)?; // Description string offset.
                let offset = row
                    .rel_offset32_or_none()?
                    .and_then(|at| redi.get(at..))
                    .ok_or_else(|| malformed("REDI", "compiler identifier outside block"))?;
                if let Some(kind) = BinaryData::compiler_cstr(offset) {
                    return Ok(Some(kind));
                }
                row.take(8)?; // Fingerprint and user data.
            }
            return Ok(None);
        }
        let Some(edit) = self.kv3_in(b"RED2", budget) else {
            return Ok(None);
        };
        Ok(edit?
            .root
            .array("m_SpecialDependencies")
            .iter()
            .filter_map(|dep| dep.str_field("m_CompilerIdentifier"))
            .find_map(|name| BinaryData::compiler(name.as_bytes())))
    }

    /// The files this resource references (`RERL`), empty when it has none.
    pub fn external_refs(&self) -> Result<Vec<ExternalRef>> {
        self.external_refs_in(&mut Budget::named("RERL"))
    }

    /// [`Resource::external_refs`], charging copied names to `budget`.
    pub fn external_refs_in(&self, budget: &mut Budget) -> Result<Vec<ExternalRef>> {
        let Some(block) = self.blocks.iter().find(|b| &b.kind == b"RERL") else {
            return Ok(Vec::new());
        };
        let body = self.body();
        // Offsets count from their own field and may point anywhere in the body, so names may
        // overlap: their copies are charged, or a small file would name gigabytes.
        let mut c = Cursor::at(body, block.offset as usize, "RERL")?;
        let list_at = c.offset32()?;
        let count = c.u32()? as usize;
        let list_len = count
            .checked_mul(16)
            .filter(|&len| len <= block.size as usize)
            .ok_or_else(|| malformed("RERL", format!("{count} references")))?;
        list_at
            .checked_add(list_len)
            .filter(|&end| end <= body.len())
            .ok_or_else(|| malformed("RERL", format!("{count} references past body end")))?;
        let mut c = Cursor::at(body, list_at, "RERL")?;
        budget.slots::<ExternalRef>(count)?;
        let mut refs = Vec::with_capacity(count);
        for _ in 0..count {
            let id = c.u64()?;
            let name_at = c.offset32()?;
            c.take(4)?;
            let name = budget.text(Cursor::at(body, name_at, "RERL name")?.cstr()?)?;
            refs.push(ExternalRef { id, name });
        }
        Ok(refs)
    }
}

enum BinaryData {
    Manifest,
    Choreography,
}

impl BinaryData {
    fn compiler_cstr(tail: &[u8]) -> Option<Self> {
        // The longest compiler identifier we recognize, including its terminator.
        let limit = b"CompileChoreoSceneFileData\0".len().min(tail.len());
        let end = tail[..limit].iter().position(|&b| b == 0)?;
        Self::compiler(&tail[..end])
    }

    fn compiler(name: &[u8]) -> Option<Self> {
        match name {
            b"CompileResourceManifest" => Some(Self::Manifest),
            b"CompileChoreoSceneFileData" => Some(Self::Choreography),
            _ => None,
        }
    }
}

fn parse_blocks(body: &[u8], table_at: usize, count: usize) -> Result<Vec<Block>> {
    let mut c = Cursor::at(body, table_at, "resource block table")?;
    let mut blocks = Vec::with_capacity(count);
    for _ in 0..count {
        let kind = c.array()?;
        // Offsets count from the offset field itself.
        let at = c.pos() as u64;
        let offset = at
            .checked_add(u64::from(c.u32()?))
            .ok_or_else(|| malformed("resource block table", "block offset overflow"))?;
        let size = c.u32()?;
        let end = offset
            .checked_add(u64::from(size))
            .ok_or_else(|| malformed("resource block table", "block end overflow"))?;
        if end > body.len() as u64 {
            return Err(malformed(
                "resource block table",
                format!(
                    "block {} at {offset}+{size} past body end ({})",
                    kind_name(&kind),
                    body.len()
                ),
            ));
        }
        blocks.push(Block {
            kind,
            offset: offset as u32,
            size,
        });
    }
    Ok(blocks)
}

pub(crate) fn kind_name(kind: &[u8; 4]) -> String {
    String::from_utf8_lossy(kind).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_compiler_identifier_outside_redi() {
        let mut bytes = [0; 48];
        bytes[24..28].copy_from_slice(&8_u32.to_le_bytes());
        bytes[28..32].copy_from_slice(&1_i32.to_le_bytes());
        bytes[36..40].copy_from_slice(&(-37_i32).to_le_bytes());
        let resource = Resource {
            bytes: &bytes,
            file_size: 48,
            version: 0,
            blocks: vec![Block {
                kind: *b"REDI",
                offset: 0,
                size: 48,
            }],
        };
        let error = resource
            .binary_data_kind(&mut Budget::default())
            .err()
            .expect("invalid REDI");
        assert_eq!(error.to_string(), "REDI: compiler identifier outside block");
    }
}
