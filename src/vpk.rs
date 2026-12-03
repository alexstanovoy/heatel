use std::borrow::Cow;
use std::hash::{BuildHasher, Hash, Hasher};

use foldhash::fast::RandomState;
use hashbrown::HashTable;

use crate::budget::Budget;
use crate::bytes::Cursor;
use crate::error::{Error, Result, malformed};
use crate::source::Source;

mod digest;
mod integrity;
mod rsa;

use integrity::{Integrity, Sections};

const SIGNATURE: u32 = 0x55AA_1234;
/// `archive_index` of an entry whose bytes follow the directory tree in the directory file itself.
const IN_DIR_FILE: u16 = 0x7FFF;
const TERMINATOR: u16 = 0xFFFF;
const RECORD_LEN: usize = 18;
/// Largest directory tree `Vpk::open` will read (`pak01_dir.vpk` is ~21 MiB).
const MAX_TREE_LEN: usize = 256 << 20;
/// Most files one VPK directory may list (`pak01_dir.vpk` has ~388k).
const MAX_FILES: usize = 1 << 20;
/// Largest single entry `Vpk::read` will allocate (preload + archive bytes).
const MAX_ENTRY_LEN: usize = 512 << 20;

/// A VPK (v1 or v2) package's directory: `pak01_dir.vpk` with its `pak01_NNN.vpk` parts, or a
/// single-file package such as `maps/dota.vpk`.
///
/// The tree stays as read, ~21 MB for `pak01_dir.vpk`; the index adds 16 bytes per file, so its
/// 388 000 entries cost no allocation each.
pub struct Vpk {
    dir_path: String,
    /// Length of the package basename with `.vpk` and `_dir` removed.
    part_prefix_len: usize,
    /// Where entries stored in the directory file start: right after the tree.
    data_start: u64,
    /// Declared length of the inline archive data section for VPK v2 (`None` for v1).
    inline_data_len: Option<u64>,
    integrity: Integrity,
    tree: Box<[u8]>,
    files: Vec<Record>,
    index: Index,
    hasher: RandomState,
}

/// Entries by the hash of (directory, name, extension): (hash, index into `files`).
type Index = HashTable<(u64, u32)>;

/// Offsets into the tree of an entry's NUL-terminated strings and of its 18-byte record.
#[derive(Clone, Copy)]
struct Record {
    ext: u32,
    dir: u32,
    name: u32,
    info: u32,
}

/// One file of a [`Vpk`].
#[derive(Clone, Copy)]
pub struct Entry<'a> {
    vpk: &'a Vpk,
    record: Record,
}

impl Vpk {
    /// Reads the package directory at `dir_path` in `src` and checks its v2 footer.
    pub fn open(src: &(impl Source + ?Sized), dir_path: &str) -> Result<Self> {
        Self::open_in(
            src,
            dir_path,
            &mut Budget::with_limit("VPK directory", MAX_TREE_LEN * 2),
        )
    }

    /// Like [`open`](Self::open), charging the directory, index, and integrity data to `budget`.
    /// Unsigned packages without chunk hashes retain the directory MD5 result for inspection
    /// with [`Self::verify_directory_md5`].
    pub fn open_in(
        src: &(impl Source + ?Sized),
        dir_path: &str,
        budget: &mut Budget,
    ) -> Result<Self> {
        let size = src.size(dir_path)?;
        let head_len = size.min(28) as usize;
        budget.bytes(head_len)?;
        let head = src.read_at(dir_path, 0, head_len)?;
        let (header_len, tree_len, sections) = parse_header(&head, size, dir_path)?;
        budget.bytes(tree_len)?;
        let tree = src.read_at(dir_path, header_len, tree_len)?;
        let integrity = match &sections {
            Some(sections) => Integrity::read(src, dir_path, &head, &tree, sections, budget)?,
            None => Integrity::default(),
        };
        let hasher = RandomState::default();
        let (files, index) = index_tree(&tree, &hasher, budget)?;
        let prefix = strip_ascii_suffix(dir_path, ".vpk");
        let part_prefix_len = strip_ascii_suffix(prefix, "_dir").len();
        Ok(Self {
            dir_path: budget.copy(dir_path)?,
            part_prefix_len,
            data_start: header_len + tree_len as u64,
            inline_data_len: sections.map(|s| s.inline.end - s.inline.start),
            integrity,
            tree: tree.into_boxed_slice(),
            files,
            index,
            hasher,
        })
    }

    /// The directory file's path in the [`Source`].
    pub fn dir_path(&self) -> &str {
        &self.dir_path
    }

    /// How many files it lists.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// Whether it lists none.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// The entry at `path` (`models/heroes/pudge/pudge.vmdl_c`). ASCII case and the choice of
    /// slash or backslash are ignored, as are leading separators.
    pub fn get(&self, path: &str) -> Option<Entry<'_>> {
        let path = path.trim_start_matches(['/', '\\']);
        let (dir, file) = path.rsplit_once(['/', '\\']).unwrap_or(("", path));
        let (name, ext) = file.rsplit_once('.').unwrap_or((file, ""));
        let key = path_key(dir, name, ext);
        let mut hasher = self.hasher.build_hasher();
        for part in key {
            part.hash(&mut hasher);
        }
        let hash = hasher.finish();
        let &(_, i) = self.index.find(hash, |&(h, i)| {
            let entry = self.entry(i);
            h == hash && path_key(entry.dir(), entry.name(), entry.ext()) == key
        })?;
        Some(self.entry(i))
    }

    /// Every file it lists, in directory order.
    pub fn entries(&self) -> impl ExactSizeIterator<Item = Entry<'_>> {
        self.files.iter().map(|&record| Entry { vpk: self, record })
    }

    fn entry(&self, i: u32) -> Entry<'_> {
        Entry {
            vpk: self,
            record: self.files[i as usize],
        }
    }

    /// The whole file at `path`, its CRC checked.
    pub fn read_file(&self, src: &(impl Source + ?Sized), path: &str) -> Result<Vec<u8>> {
        self.read_file_in(
            src,
            path,
            &mut Budget::with_limit("VPK entry", MAX_ENTRY_LEN),
        )
    }

    /// Like [`read_file`](Self::read_file), charging the entry's bytes to `budget` before reading.
    pub fn read_file_in(
        &self,
        src: &(impl Source + ?Sized),
        path: &str,
        budget: &mut Budget,
    ) -> Result<Vec<u8>> {
        let entry = self
            .get(path)
            .ok_or_else(|| Error::NotFound(format!("{}:{path}", self.dir_path)))?;
        self.read_in(src, entry, budget)
    }

    /// The entry's bytes (preload, then the archive part's), its CRC checked.
    pub fn read(&self, src: &(impl Source + ?Sized), entry: Entry<'_>) -> Result<Vec<u8>> {
        self.read_in(
            src,
            entry,
            &mut Budget::with_limit("VPK entry", MAX_ENTRY_LEN),
        )
    }

    /// Like [`read`](Self::read), charging the entry's bytes to `budget` before reading.
    pub fn read_in(
        &self,
        src: &(impl Source + ?Sized),
        entry: Entry<'_>,
        budget: &mut Budget,
    ) -> Result<Vec<u8>> {
        if !std::ptr::eq(self, entry.vpk) {
            return Err(malformed("VPK entry", "entry belongs to another package"));
        }
        let len = entry.archive_len() as usize;
        let preload = entry.preload();
        let Some(total) = len
            .checked_add(preload.len())
            .filter(|&total| total <= MAX_ENTRY_LEN)
        else {
            return Err(malformed(
                "VPK entry",
                format!(
                    "{}:{}: size {} exceeds {MAX_ENTRY_LEN}",
                    self.dir_path,
                    entry.path(),
                    entry.size()
                ),
            ));
        };
        budget.charge(total)?;
        let tail = if len == 0 {
            Vec::new()
        } else {
            if !preload.is_empty() {
                budget.check_peak(len)?;
            }
            let (part, offset) = self.location(entry, len)?;
            src.read_at(&part, offset, len)?
        };
        let data = if preload.is_empty() {
            tail
        } else {
            [preload, &tail].concat()
        };
        let actual = crc32fast::hash(&data);
        if actual != entry.crc() {
            return Err(Error::Crc {
                path: format!("{}:{}", self.dir_path, entry.path()),
                expected: entry.crc(),
                actual,
            });
        }
        if self.inline_data_len.is_some_and(|len| len != 0) {
            self.verify_directory_md5()?;
        }
        Ok(data)
    }

    /// Reports any directory checksum error recorded when opening an unsigned v2 package
    /// without chunk hashes. For inline payloads, reads report this error after the member CRC.
    pub fn verify_directory_md5(&self) -> Result<()> {
        self.integrity.check_directory_checksum(&self.dir_path)
    }

    /// Checks the MD5 and BLAKE3 chunk hash records for a numbered archive using bounded scratch
    /// space. Regular package reads use member CRCs, which allow a single range request per
    /// numbered member.
    pub fn verify_numbered_md5_in(
        &self,
        src: &(impl Source + ?Sized),
        archive: u16,
        budget: &mut Budget,
    ) -> Result<()> {
        if archive == IN_DIR_FILE {
            return Err(malformed("VPK", "expected a numbered archive index"));
        }
        let path = self.part_path(archive);
        let size = src.size(&path)?;
        self.integrity
            .verify_archive(src, &path, archive, 0..size, budget)
    }

    /// Checks the chunk hash records (MD5 or BLAKE3) for a numbered archive using bounded scratch
    /// space. Alias for [`Self::verify_numbered_md5_in`].
    pub fn verify_numbered_chunks_in(
        &self,
        src: &(impl Source + ?Sized),
        archive: u16,
        budget: &mut Budget,
    ) -> Result<()> {
        self.verify_numbered_md5_in(src, archive, budget)
    }

    /// The file and offset holding the entry's archive bytes.
    fn location(&self, entry: Entry<'_>, len: usize) -> Result<(Cow<'_, str>, u64)> {
        let archive = entry.archive_index();
        if archive == IN_DIR_FILE {
            let rel = u64::from(entry.archive_offset());
            let end = rel.checked_add(len as u64).ok_or_else(|| {
                malformed(
                    "VPK entry",
                    format!("{}: inline offset overflows", entry.path()),
                )
            })?;
            if let Some(limit) = self.inline_data_len
                && end > limit
            {
                return Err(malformed(
                    "VPK entry",
                    format!(
                        "{}: inline range {rel}..{end} crosses inline section ({limit})",
                        entry.path()
                    ),
                ));
            }
            let abs = self.data_start.checked_add(rel).ok_or_else(|| {
                malformed(
                    "VPK entry",
                    format!("{}: inline offset overflows", entry.path()),
                )
            })?;
            return Ok((Cow::Borrowed(&self.dir_path), abs));
        }
        Ok((
            Cow::Owned(self.part_path(archive)),
            u64::from(entry.archive_offset()),
        ))
    }

    fn part_path(&self, archive: u16) -> String {
        let prefix = &self.dir_path[..self.part_prefix_len];
        format!("{prefix}_{archive:03}.vpk")
    }
}

fn parse_header(head: &[u8], size: u64, dir_path: &str) -> Result<(u64, usize, Option<Sections>)> {
    let mut header = Cursor::new(head, "VPK header");
    let signature = header.u32()?;
    let version = header.u32()?;
    let tree_len = header.u32()? as usize;
    if signature != SIGNATURE {
        return Err(malformed(
            "VPK header",
            format!("{dir_path}: signature {signature:08x}"),
        ));
    }
    if tree_len > MAX_TREE_LEN {
        return Err(malformed(
            "VPK header",
            format!("{dir_path}: directory tree of {tree_len} bytes exceeds {MAX_TREE_LEN}"),
        ));
    }
    let header_len = match version {
        1 => 12u64,
        2 => 28,
        _ => {
            return Err(malformed(
                "VPK header",
                format!("{dir_path}: version {version}"),
            ));
        }
    };
    let data_start = header_len
        .checked_add(tree_len as u64)
        .filter(|&end| end <= size)
        .ok_or_else(|| {
            malformed(
                "VPK header",
                format!("{dir_path}: directory tree extends past EOF"),
            )
        })?;
    let sections = (version == 2)
        .then(|| Sections::read(&mut header, data_start, size))
        .transpose()?;
    Ok((header_len, tree_len, sections))
}

fn strip_ascii_suffix<'a>(name: &'a str, suffix: &str) -> &'a str {
    name.split_at_checked(name.len().saturating_sub(suffix.len()))
        .filter(|(_, end)| end.eq_ignore_ascii_case(suffix))
        .map_or(name, |(start, _)| start)
}

/// Hash the same normalized bytes for directory insertion and lookup without making path copies.
#[derive(Clone, Copy)]
struct PathPart<'a>(&'a str);

impl<'a> PathPart<'a> {
    fn directory(dir: &'a str) -> Self {
        Self(dir.trim_start_matches(['/', '\\']))
    }

    fn bytes(self) -> impl Iterator<Item = u8> + 'a {
        self.0.bytes().map(|byte| {
            if byte == b'\\' {
                b'/'
            } else {
                byte.to_ascii_lowercase()
            }
        })
    }
}

impl PartialEq for PathPart<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.0.len() == other.0.len() && (self.0 == other.0 || self.bytes().eq(other.bytes()))
    }
}

impl Hash for PathPart<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_usize(self.0.len());
        let mut buffer = [0; 64];
        let mut bytes = self.bytes();
        for chunk in self.0.as_bytes().chunks(64) {
            let folded = &mut buffer[..chunk.len()];
            for (slot, byte) in folded.iter_mut().zip(&mut bytes) {
                *slot = byte;
            }
            state.write(folded);
        }
    }
}

fn path_key<'a>(dir: &'a str, name: &'a str, ext: &'a str) -> [PathPart<'a>; 3] {
    [PathPart(ext), PathPart::directory(dir), PathPart(name)]
}

/// Walks the tree (extension → directory → name → record), checking every bound.
fn index_tree(
    tree: &[u8],
    hasher: &RandomState,
    budget: &mut Budget,
) -> Result<(Vec<Record>, Index)> {
    let mut files = Vec::new();
    let mut index = HashTable::new();
    let mut c = Cursor::new(tree, "VPK directory");
    loop {
        let ext_at = c.pos() as u32;
        let ext = c.cstr()?;
        if ext.is_empty() {
            return Ok((files, index));
        }
        let ext = text(ext)?;
        // Reuse the shared prefix of each entry's hash in directory order.
        let extension_part = PathPart(ext);
        let mut extension_hash = hasher.build_hasher();
        extension_part.hash(&mut extension_hash);
        loop {
            let dir_at = c.pos() as u32;
            let dir = c.cstr()?;
            if dir.is_empty() {
                break;
            }
            let dir = text(dir)?;
            let directory_part = PathPart::directory(dir);
            let mut directory_hash = extension_hash.clone();
            directory_part.hash(&mut directory_hash);
            loop {
                let name_at = c.pos() as u32;
                let name = c.cstr()?;
                if name.is_empty() {
                    break;
                }
                if files.len() >= MAX_FILES {
                    return Err(malformed(
                        "VPK directory",
                        format!("more than {MAX_FILES} entries"),
                    ));
                }
                budget.slots::<(Record, (u64, u32))>(1)?;
                let info = c.pos() as u32;
                let mut record = Cursor::new(c.take(RECORD_LEN)?, "VPK entry");
                record.take(4)?;
                let preload = record.u16()? as usize;
                record.take(10)?;
                if record.u16()? != TERMINATOR {
                    return Err(malformed("VPK entry", format!("no terminator at {info}")));
                }
                c.take(preload)?;
                let name = text(name)?;
                let name_part = PathPart(name);
                let key = [extension_part, directory_part, name_part];
                let mut entry_hash = directory_hash.clone();
                name_part.hash(&mut entry_hash);
                let hash = entry_hash.finish();
                // Copies of one path share a hash and would make every insert walk all of them.
                let listed = index.find(hash, |&(h, i)| {
                    let r = files[i as usize];
                    h == hash
                        && path_key(
                            string_at(tree, r.dir),
                            string_at(tree, r.name),
                            string_at(tree, r.ext),
                        ) == key
                });
                if listed.is_some() {
                    return Err(malformed(
                        "VPK directory",
                        format!("{dir}/{name}.{ext} is listed twice"),
                    ));
                }
                index.insert_unique(hash, (hash, files.len() as u32), |&(h, _)| h);
                files.push(Record {
                    ext: ext_at,
                    dir: dir_at,
                    name: name_at,
                    info,
                });
            }
        }
    }
}

/// A tree string; the tree writes an empty directory or extension as a single space.
fn text(bytes: &[u8]) -> Result<&str> {
    std::str::from_utf8(bytes)
        .map_err(|_| malformed("VPK directory", "a name is not UTF-8"))
        .map(|s| if s == " " { "" } else { s })
}

/// The tree string at `offset`, which index_tree checked is UTF-8 and NUL-terminated.
fn string_at(tree: &[u8], offset: u32) -> &str {
    let rest = &tree[offset as usize..];
    let len = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
    text(&rest[..len]).unwrap_or_default()
}

impl<'a> Entry<'a> {
    fn string(&self, offset: u32) -> &'a str {
        string_at(&self.vpk.tree, offset)
    }

    fn field(&self, at: usize, len: usize) -> &'a [u8] {
        let start = self.record.info as usize + at;
        &self.vpk.tree[start..start + len]
    }

    /// The file's directory (`models/heroes/pudge`; empty at the root).
    pub fn dir(&self) -> &'a str {
        self.string(self.record.dir)
    }

    /// The file's name without extension.
    pub fn name(&self) -> &'a str {
        self.string(self.record.name)
    }

    /// The file's extension (`vmdl_c`).
    pub fn ext(&self) -> &'a str {
        self.string(self.record.ext)
    }

    /// `dir/name.ext`, as [`Vpk::get`] takes it.
    pub fn path(&self) -> String {
        let (dir, name, ext) = (self.dir(), self.name(), self.ext());
        let mut path = String::with_capacity(dir.len() + name.len() + ext.len() + 2);
        if !dir.is_empty() {
            path.push_str(dir);
            path.push('/');
        }
        path.push_str(name);
        if !ext.is_empty() {
            path.push('.');
            path.push_str(ext);
        }
        path
    }

    fn u16_at(&self, at: usize) -> u16 {
        let b = self.field(at, 2);
        u16::from_le_bytes([b[0], b[1]])
    }

    fn u32_at(&self, at: usize) -> u32 {
        let b = self.field(at, 4);
        u32::from_le_bytes([b[0], b[1], b[2], b[3]])
    }

    /// The CRC32 of the whole file, checked on read.
    pub fn crc(&self) -> u32 {
        self.u32_at(0)
    }

    /// The first bytes of the file, stored in the directory tree.
    pub fn preload(&self) -> &'a [u8] {
        self.field(RECORD_LEN, self.u16_at(4) as usize)
    }

    /// Which archive holds the file's data (`0x7fff`: the directory file itself).
    pub fn archive_index(&self) -> u16 {
        self.u16_at(6)
    }

    /// Where in that archive the data starts.
    pub fn archive_offset(&self) -> u32 {
        self.u32_at(8)
    }

    /// Bytes stored in the archive part, after the preload.
    pub fn archive_len(&self) -> u32 {
        self.u32_at(12)
    }

    /// The whole file's size.
    pub fn size(&self) -> u64 {
        self.preload().len() as u64 + u64::from(self.archive_len())
    }
}
