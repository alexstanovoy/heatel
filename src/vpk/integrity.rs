//! VPK v2 directory checksums and signatures.

use std::ops::Range;

use super::digest::{Blake3, Md5, Sha256};
use super::{IN_DIR_FILE, SIGNATURE, rsa};
use crate::budget::Budget;
use crate::bytes::Cursor;
use crate::error::{Result, malformed};
use crate::source::Source;

const CHECKSUM_BYTES: usize = 48;
const CHUNK_RECORD_BYTES: usize = 28;
const MAX_CHUNK_TABLE_BYTES: usize = (1 << 20) * CHUNK_RECORD_BYTES;
const MAX_HASH_BUFFER: usize = 1 << 20;

pub(super) struct Sections {
    pub inline: Range<u64>,
    archive_md5: Range<u64>,
    checksums: Range<u64>,
    signature: Range<u64>,
}

impl Sections {
    pub(super) fn read(header: &mut Cursor<'_>, mut start: u64, size: u64) -> Result<Self> {
        let mut section = || -> Result<Range<u64>> {
            let len = u64::from(header.u32()?);
            let end = start
                .checked_add(len)
                .filter(|&end| end <= size)
                .ok_or_else(|| malformed("VPK header", "v2 sections extend past EOF"))?;
            let range = start..end;
            start = end;
            Ok(range)
        };
        Ok(Self {
            inline: section()?,
            archive_md5: section()?,
            checksums: section()?,
            signature: section()?,
        })
    }
}

#[derive(Default)]
pub(super) struct Integrity {
    /// Unsigned archives without a chunk table permit CRC-based extraction of numbered members.
    directory_checksum_error: Option<&'static str>,
    chunks: Vec<ChunkHash>,
}

impl Integrity {
    pub(super) fn read(
        src: &(impl Source + ?Sized),
        path: &str,
        header: &[u8],
        tree: &[u8],
        sections: &Sections,
        budget: &mut Budget,
    ) -> Result<Self> {
        let table_len = (sections.archive_md5.end - sections.archive_md5.start) as usize;
        if table_len > MAX_CHUNK_TABLE_BYTES {
            return Err(malformed("VPK", "archive hash table is too large"));
        }
        let checksums = read_checksums(src, path, &sections.checksums, budget)?;
        // In the absence of a checksum footer, allow older directories with opaque trailing data.
        let has_table = table_len.is_multiple_of(CHUNK_RECORD_BYTES);
        if checksums.is_some() && !has_table {
            return Err(malformed("VPK", "misaligned archive hash table"));
        }
        let mut integrity = Self::default();
        if checksums.is_some() || (has_table && table_len != 0) {
            budget.bytes(table_len)?;
            let table = src.read_at(path, sections.archive_md5.start, table_len)?;
            if let Some(checksums) = checksums {
                integrity.directory_checksum_error = verify_checksums(
                    src,
                    path,
                    [header, tree, &table],
                    checksums,
                    sections,
                    budget,
                )?;
            }
            integrity.chunks = read_chunk_hashes(&table, budget)?;
        }
        verify_signature(src, path, sections, checksums, budget)?;
        integrity.verify_archive(src, path, IN_DIR_FILE, sections.inline.clone(), budget)?;
        Ok(integrity)
    }

    pub(super) fn check_directory_checksum(&self, path: &str) -> Result<()> {
        self.directory_checksum_error
            .map_or(Ok(()), |kind| Err(bad_digest(path, kind)))
    }

    pub(super) fn verify_archive(
        &self,
        src: &(impl Source + ?Sized),
        path: &str,
        archive: u16,
        region: Range<u64>,
        budget: &Budget,
    ) -> Result<()> {
        let first = self.chunks.partition_point(|chunk| chunk.archive < archive);
        let last = self
            .chunks
            .partition_point(|chunk| chunk.archive <= archive);
        let mut previous_end = region.start;
        for chunk in &self.chunks[first..last] {
            // Ranges in the table are relative to their data section. Requiring ordered,
            // disjoint ranges after sorting bounds total hashing work by the archive size.
            let (start, end) = region
                .start
                .checked_add(u64::from(chunk.offset))
                .and_then(|start| {
                    start
                        .checked_add(u64::from(chunk.len))
                        .map(|end| (start, end))
                })
                .filter(|&(_, end)| end <= region.end)
                .ok_or_else(|| malformed("VPK", format!("{path}: archive hash range past EOF")))?;
            if start < previous_end {
                return Err(malformed(
                    "VPK",
                    format!("{path}: overlapping archive hash ranges"),
                ));
            }
            previous_end = end;
            match chunk.algorithm {
                ChunkAlgorithm::Md5 => {
                    let mut digest = Md5::new();
                    stream(src, path, start..end, budget, |bytes| digest.update(bytes))?;
                    if digest.finish() != chunk.digest {
                        return Err(bad_digest(path, "archive chunk MD5"));
                    }
                }
                ChunkAlgorithm::Blake3 => {
                    let mut digest = Blake3::new();
                    stream(src, path, start..end, budget, |bytes| digest.update(bytes))?;
                    if digest.finish()[..16] != chunk.digest {
                        return Err(bad_digest(path, "archive chunk BLAKE3"));
                    }
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ChunkAlgorithm {
    Md5,
    Blake3,
}

struct ChunkHash {
    archive: u16,
    algorithm: ChunkAlgorithm,
    offset: u32,
    len: u32,
    digest: [u8; 16],
}

fn read_chunk_hashes(table: &[u8], budget: &mut Budget) -> Result<Vec<ChunkHash>> {
    let count = table.len() / CHUNK_RECORD_BYTES;
    budget.slots::<ChunkHash>(count)?;
    let mut chunks = Vec::with_capacity(count);
    let mut table = Cursor::new(table, "VPK archive hashes");
    for _ in 0..count {
        let archive = table.u16()?;
        let algorithm = table.u16()?;
        let offset = table.u32()?;
        let len = table.u32()?;
        let digest = table.array()?;
        let (archive, algorithm) = match (archive, algorithm) {
            (0, 0x8000) => (IN_DIR_FILE, ChunkAlgorithm::Md5), // Older encoding of the inline archive index.
            (_, 0) => (archive, ChunkAlgorithm::Md5),
            (_, 1) => (archive, ChunkAlgorithm::Blake3),
            _ => {
                return Err(malformed(
                    "VPK",
                    format!("unknown archive hash type {algorithm}"),
                ));
            }
        };
        chunks.push(ChunkHash {
            archive,
            algorithm,
            offset,
            len,
            digest,
        });
    }
    // Conflicting digests for one range must select the same failure across sorts.
    chunks.sort_unstable_by_key(|chunk| {
        (
            chunk.archive,
            chunk.offset,
            chunk.len,
            chunk.algorithm,
            chunk.digest,
        )
    });
    Ok(chunks)
}

fn read_checksums(
    src: &(impl Source + ?Sized),
    path: &str,
    section: &Range<u64>,
    budget: &Budget,
) -> Result<Option<[[u8; 16]; 3]>> {
    let len = section.end - section.start;
    if len == 0 {
        return Ok(None);
    }
    if len < CHECKSUM_BYTES as u64 {
        return Err(malformed("VPK", "incomplete directory checksum section"));
    }
    budget.check_peak(CHECKSUM_BYTES)?;
    let data = src.read_at(path, section.start, CHECKSUM_BYTES)?;
    let (digests, _) = data.as_chunks::<16>();
    let digests = digests
        .try_into()
        .map_err(|_| malformed("VPK", "short directory checksum read"))?;
    Ok(Some(digests))
}

fn verify_checksums(
    src: &(impl Source + ?Sized),
    path: &str,
    [header, tree, table]: [&[u8]; 3],
    checksums: [[u8; 16]; 3],
    sections: &Sections,
    budget: &Budget,
) -> Result<Option<&'static str>> {
    let [tree_md5, table_md5, whole_md5] = checksums;
    let mismatch = if Md5::hash(tree) != tree_md5 {
        Some("directory tree MD5")
    } else if Md5::hash(table) != table_md5 {
        Some("archive hash table MD5")
    } else {
        None
    };
    if let Some(kind) = mismatch
        && !sections.signature.is_empty()
    {
        return Err(bad_digest(path, kind));
    }
    let mut digest = Md5::new();
    digest.update(header);
    digest.update(tree);
    stream(src, path, sections.inline.clone(), budget, |bytes| {
        digest.update(bytes)
    })?;
    digest.update(table);
    digest.update(&tree_md5);
    digest.update(&table_md5);
    if digest.finish() == whole_md5 {
        return Ok(None);
    }
    // Many old unsigned VPKs left stale section checksums, but computed a valid whole-file MD5.
    let kind = mismatch.unwrap_or("whole directory MD5");
    if sections.signature.is_empty() && table.is_empty() {
        return Ok(Some(kind));
    }
    Err(bad_digest(path, kind))
}

fn verify_signature(
    src: &(impl Source + ?Sized),
    path: &str,
    sections: &Sections,
    checksums: Option<[[u8; 16]; 3]>,
    budget: &Budget,
) -> Result<()> {
    let section = &sections.signature;
    let len = (section.end - section.start) as usize;
    if len == 0 {
        return Ok(());
    }
    if len > 8 + rsa::MAX_KEY_BYTES + rsa::MAX_SIGNATURE_BYTES {
        return Err(malformed("VPK signature", "oversized section"));
    }
    budget.check_peak(len)?;
    let data = src.read_at(path, section.start, len)?;
    let mut footer = Cursor::new(&data, "VPK signature");
    let first = footer.u32()?;

    if len == 20 && first == SIGNATURE {
        let kind = footer.u32()?;
        let key_len = footer.len32()?;
        let sig_len = footer.len32()?;
        footer.u32()?; // Reserved.
        if key_len == 0 && sig_len == 0 {
            return Ok(());
        }
        if kind != 1 || key_len > rsa::MAX_KEY_BYTES || sig_len > rsa::MAX_SIGNATURE_BYTES {
            return Err(malformed(
                "VPK signature",
                "invalid extended signature header",
            ));
        }
        let total = key_len + sig_len;
        let size = src.size(path)?;
        if section
            .end
            .checked_add(total as u64)
            .is_none_or(|end| end > size)
        {
            return Err(malformed("VPK signature", "extended signature past EOF"));
        }
        budget.check_peak(len + total)?;
        let payload = src.read_at(path, section.end, total)?;
        let (key, signature) = payload
            .split_at_checked(key_len)
            .ok_or_else(|| malformed("VPK signature", "short extended signature read"))?;
        let [_, _, whole_md5] = checksums
            .ok_or_else(|| malformed("VPK signature", "missing signed directory checksum"))?;
        return check_signature(path, key, signature, &Sha256::hash(&whole_md5));
    }

    let key_len = first as usize;
    if key_len > rsa::MAX_KEY_BYTES {
        return Err(malformed("VPK signature", "oversized public key"));
    }
    let key = footer.take(key_len)?;
    let sig_len = footer.len32()?;
    if sig_len > rsa::MAX_SIGNATURE_BYTES {
        return Err(malformed("VPK signature", "oversized signature"));
    }
    let signature = footer.take(sig_len)?;
    if !footer.rest().is_empty() {
        return Err(malformed("VPK signature", "unexpected signature data"));
    }
    // The DER and signature bytes are still live during the prefix read.
    budget.check_peak(len + (section.start.min(MAX_HASH_BUFFER as u64) as usize))?;
    let mut digest = Sha256::new();
    stream(src, path, 0..section.start, budget, |bytes| {
        digest.update(bytes)
    })?;
    check_signature(path, key, signature, &digest.finish())
}

fn check_signature(path: &str, key: &[u8], signature: &[u8], digest: &[u8; 32]) -> Result<()> {
    rsa::verify(key, signature, digest)
        .ok_or_else(|| malformed("VPK signature", format!("{path}: invalid RSA signature")))
}

fn stream(
    src: &(impl Source + ?Sized),
    path: &str,
    range: Range<u64>,
    budget: &Budget,
    mut update: impl FnMut(&[u8]),
) -> Result<()> {
    let block_len = (range.end - range.start).min(MAX_HASH_BUFFER as u64) as usize;
    budget.check_peak(block_len)?;
    let mut offset = range.start;
    while offset < range.end {
        let count = (range.end - offset).min(block_len as u64) as usize;
        let bytes = src.read_at(path, offset, count)?;
        if bytes.len() != count {
            return Err(malformed("VPK", format!("{path}: short checksum read")));
        }
        update(&bytes);
        offset += count as u64;
    }
    Ok(())
}

fn bad_digest(path: &str, kind: &str) -> crate::error::Error {
    malformed("VPK", format!("{path}: invalid {kind}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_checksum_order_breaks_equal_ranges_by_digest() {
        let mut table = Vec::new();
        for digest in [[2; 16], [1; 16]] {
            table.extend_from_slice(&[0; 8]); // Archive 0, algorithm MD5, offset 0.
            table.extend_from_slice(&1u32.to_le_bytes());
            table.extend_from_slice(&digest);
        }
        let chunks = read_chunk_hashes(&table, &mut Budget::default()).unwrap();
        assert_eq!([chunks[0].digest, chunks[1].digest], [[1; 16], [2; 16]]);
    }

    #[test]
    fn blake3_archive_chunk_rows_verify_and_reject_tampered_payloads() {
        struct Mem(Vec<u8>);
        impl Source for Mem {
            fn size(&self, _path: &str) -> Result<u64> {
                Ok(self.0.len() as u64)
            }
            fn read_at(&self, _path: &str, offset: u64, len: usize) -> Result<Vec<u8>> {
                let start = offset as usize;
                Ok(self.0[start..start + len].to_vec())
            }
        }

        let payload: Vec<u8> = (0..3000usize).map(|i| (i % 251) as u8).collect();
        let digest = Blake3::hash(&payload);
        let mut table = Vec::new();
        table.extend_from_slice(&0u16.to_le_bytes()); // archive 0
        table.extend_from_slice(&1u16.to_le_bytes()); // algorithm 1 (BLAKE3)
        table.extend_from_slice(&0u32.to_le_bytes()); // offset 0
        table.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        table.extend_from_slice(&digest[..16]);

        let integrity = Integrity {
            directory_checksum_error: None,
            chunks: read_chunk_hashes(&table, &mut Budget::default()).unwrap(),
        };
        assert_eq!(integrity.chunks.len(), 1);
        assert_eq!(integrity.chunks[0].algorithm, ChunkAlgorithm::Blake3);

        let budget = Budget::default();
        integrity
            .verify_archive(
                &Mem(payload.clone()),
                "pak01_000.vpk",
                0,
                0..payload.len() as u64,
                &budget,
            )
            .unwrap();

        let mut tampered = payload;
        tampered[2048] ^= 0x01;
        let err = integrity
            .verify_archive(&Mem(tampered), "pak01_000.vpk", 0, 0..3000, &budget)
            .unwrap_err();
        assert!(
            err.to_string().contains("archive chunk BLAKE3"),
            "unexpected error: {err}"
        );
    }
}
