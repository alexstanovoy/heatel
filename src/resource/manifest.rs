use crate::budget::Budget;
use crate::bytes::Cursor;
use crate::error::{Result, malformed};
use crate::kv3::Value;
use crate::resource::Resource;

const MANIFEST: &str = "resource manifest";
const MANIFEST_COMPILER: &str = "CompileResourceManifest";
const MANIFEST_FIELD: &str = "resourceManifest";

pub(super) fn read_if_recognized(
    resource: &Resource,
    bytes: &[u8],
    budget: &mut Budget,
) -> Option<Result<Value>> {
    // The resource envelope has no type tag. Check for a group table offset before examining
    // the edit info, so unrelated binary DATA does not incur metadata decompression.
    let offset = u32::from_le_bytes(bytes.first_chunk::<4>().copied()?);
    if resource.version() != 1 || !(8..=bytes.len()).contains(&(offset as usize)) {
        return None;
    }
    match has_manifest_compiler(resource, budget) {
        Ok(false) => None,
        Ok(true) => Some(read(bytes, budget)),
        Err(error) => Some(Err(error)),
    }
}

fn has_manifest_compiler(resource: &Resource, budget: &mut Budget) -> Result<bool> {
    if let Some(redi) = resource.block(b"REDI") {
        let mut c = Cursor::new(redi, MANIFEST);
        c.take(24)?; // The fourth REDI table lists special dependencies.
        let start = c.offset32()?;
        let count = c.len32()?;
        if count == 0 {
            return Ok(false);
        }
        let mut dependencies = table(redi, start, count, 16)?;
        dependencies.take(4)?; // Description string offset.
        let identifier = dependencies.offset32()?;
        return Ok(redi
            .get(identifier..)
            .is_some_and(|string| string.starts_with(b"CompileResourceManifest\0")));
    }
    let Some(edit) = resource.kv3_in(b"RED2", budget) else {
        return Ok(false);
    };
    let edit = edit?;
    Ok(edit
        .root
        .array("m_SpecialDependencies")
        .first()
        .and_then(|dep| dep.str_field("m_CompilerIdentifier"))
        == Some(MANIFEST_COMPILER))
}

fn read(bytes: &[u8], budget: &mut Budget) -> Result<Value> {
    let mut header = Cursor::new(bytes, MANIFEST);
    let start = relative_offset(&mut header)?;
    let count = header.len32()?;
    let mut groups = table(bytes, start, count, 8)?;
    let values = if count == 1 {
        // Source2Viewer's KV3 projection exposes a single group as the flat resource list.
        read_group(bytes, &mut groups, budget)?
    } else {
        budget.slots::<Value>(count)?;
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            out.push(Value::Array(read_group(bytes, &mut groups, budget)?));
        }
        out
    };
    budget.node(0)?;
    budget.string_of(MANIFEST_FIELD.len())?;
    Ok(Value::object([(MANIFEST_FIELD, Value::Array(values))]))
}

fn read_group(bytes: &[u8], groups: &mut Cursor, budget: &mut Budget) -> Result<Vec<Value>> {
    let start = relative_offset(groups)?;
    let count = groups.len32()?;
    let mut entries = table(bytes, start, count, 4)?;
    budget.slots::<Value>(count)?;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let start = relative_offset(&mut entries)?;
        let tail = bytes
            .get(start..)
            .ok_or_else(|| malformed(MANIFEST, "resource name outside DATA"))?;
        let name = Cursor::new(tail, MANIFEST).cstr()?;
        out.push(Value::String(budget.text(name)?));
    }
    Ok(out)
}

fn relative_offset(cursor: &mut Cursor) -> Result<usize> {
    let field = cursor.pos();
    field
        .checked_add_signed(cursor.i32()? as isize)
        .ok_or_else(|| malformed(MANIFEST, "relative offset overflow"))
}

fn table(bytes: &[u8], start: usize, count: usize, width: usize) -> Result<Cursor<'_>> {
    count
        .checked_mul(width)
        .and_then(|size| start.checked_add(size))
        .filter(|&end| end <= bytes.len())
        .ok_or_else(|| malformed(MANIFEST, "table outside its block"))?;
    let mut cursor = Cursor::new(bytes, MANIFEST);
    cursor.take(start)?;
    Ok(cursor)
}
