//! A compiled choreography list has a table of scene envelopes and a shared string pool.
//! Each envelope points at either a plain BVCD scene or a Valve LZMA1 block.

use crate::Budget;
use crate::bytes::Cursor;
use crate::error::{Result, malformed};
use crate::kv3::{Object, Value};
use std::borrow::Cow;

mod lzma;
mod scene;

const WHAT: &str = "choreography";
const MAX_SCENES: usize = 1 << 16;
const MAX_STRINGS: usize = 1 << 18;
const MAX_STRING: usize = 1 << 16;

pub(super) fn read(bytes: &[u8], budget: &mut Budget) -> Result<Value> {
    let mut c = Cursor::new(bytes, WHAT);
    let scenes_at = offset(&mut c)?;
    let scene_count = c.len32()?;
    let offsets_at = offset(&mut c)?;
    let string_count = c.len32()?;
    let strings_at = offset(&mut c)?;
    let pool_size = c.len32()?;
    if scenes_at < c.pos() || scene_count > MAX_SCENES || string_count > MAX_STRINGS {
        return Err(malformed(WHAT, "invalid scene or string table"));
    }
    let pool = span(bytes, strings_at, pool_size)?;
    let offsets = span(bytes, offsets_at, string_count * 4)?;
    budget.slots::<&str>(string_count)?;
    let mut strings = Vec::with_capacity(string_count);
    for &word in offsets.as_chunks::<4>().0 {
        strings.push(string_at(pool, u32::from_le_bytes(word) as usize, budget)?);
    }
    span(bytes, scenes_at, scene_count * 24)?;
    c.take(scenes_at - c.pos())?;
    budget.slots::<Value>(scene_count)?;
    let mut scenes = Vec::with_capacity(scene_count);
    for _ in 0..scene_count {
        let name = string_at(bytes, offset(&mut c)?, budget)?;
        let scene_at = offset(&mut c)?;
        let stored = c.len32()?;
        if stored > lzma::MAX_SCENE + 17 {
            return Err(malformed(WHAT, "stored scene exceeds limit"));
        }
        let duration = c.i32()?;
        let sound_duration = c.i32()?;
        let has_sounds = c.u32()?;
        if has_sounds > 1 {
            return Err(malformed(WHAT, "invalid sound flag"));
        }
        let payload = unpack(span(bytes, scene_at, stored)?, budget)?;
        let mut row = scene::read(&payload, &strings, budget)?;
        add(&mut row, "name", Value::String(budget.copy(name)?), budget)?;
        add(&mut row, "duration", duration.into(), budget)?;
        add(&mut row, "sound_duration", sound_duration.into(), budget)?;
        add(&mut row, "has_sounds", (has_sounds == 1).into(), budget)?;
        scenes.push(row.into());
    }
    object([("scenes", scenes.into())], budget).map(Value::Object)
}

fn offset(c: &mut Cursor) -> Result<usize> {
    c.pos()
        .checked_add_signed(c.i32()? as isize)
        .ok_or_else(|| malformed(WHAT, "relative offset overflow"))
}

fn span(bytes: &[u8], at: usize, size: usize) -> Result<&[u8]> {
    bytes
        .get(at..)
        .and_then(|rest| rest.get(..size))
        .ok_or_else(|| malformed(WHAT, "data outside scene list"))
}

fn string_at<'a>(bytes: &'a [u8], at: usize, budget: &mut Budget) -> Result<&'a str> {
    let rest = bytes
        .get(at..)
        .ok_or_else(|| malformed(WHAT, "string offset"))?;
    let limit = rest.len().min(MAX_STRING + 1).min(budget.left());
    let bytes = Cursor::new(&rest[..limit], WHAT).cstr()?;
    budget.charge(bytes.len() + 1)?; // Multiple records can point at the same text.
    std::str::from_utf8(bytes).map_err(|_| malformed(WHAT, "invalid scene string"))
}

fn unpack<'a>(bytes: &'a [u8], budget: &mut Budget) -> Result<Cow<'a, [u8]>> {
    let Some(rest) = bytes.strip_prefix(b"LZMA") else {
        if bytes.len() > lzma::MAX_SCENE {
            return Err(malformed(WHAT, "scene exceeds limit"));
        }
        return Ok(Cow::Borrowed(bytes));
    };
    let mut c = Cursor::new(rest, WHAT);
    let size = c.len32()?;
    let packed = c.len32()?;
    if c.remaining().checked_sub(5) != Some(packed) {
        return Err(malformed(WHAT, "compressed scene length"));
    }
    lzma::decode(c.rest(), size, budget).map(Cow::Owned)
}

fn object<const N: usize>(fields: [(&str, Value); N], budget: &mut Budget) -> Result<Object> {
    budget.slots::<(String, Value)>(N)?;
    let mut row = Object::with_capacity(N);
    for (key, value) in fields {
        row.insert(budget.copy(key)?, value);
    }
    Ok(row)
}

// Optional event and curve fields have a small fixed maximum per record.
fn add(row: &mut Object, key: &str, value: Value, budget: &mut Budget) -> Result<()> {
    budget.slots::<(String, Value)>(1)?;
    let key = budget.copy(key)?;
    row.reserve_exact(1);
    row.insert(key, value);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiler_recognition_requires_the_exact_terminated_redi_identifier() {
        use crate::resource::BinaryData;
        assert!(matches!(
            BinaryData::compiler_cstr(b"CompileChoreoSceneFileData\0more strings"),
            Some(BinaryData::Choreography)
        ));
        assert!(BinaryData::compiler_cstr(b"CompileChoreoSceneFileData").is_none());
        assert!(BinaryData::compiler_cstr(b"CompileChoreoSceneFileDatabase\0").is_none());
    }

    #[test]
    fn audit_binary_type_uses_the_first_recognized_compiler_in_either_edit_format() {
        use crate::resource::{BinaryData, Block, Resource};
        let mut redi = vec![0; 64];
        redi[24..28].copy_from_slice(&8i32.to_le_bytes());
        redi[28..32].copy_from_slice(&2i32.to_le_bytes());
        for (field, name) in [
            (36, "CustomPreprocessor"),
            (52, "CompileChoreoSceneFileData"),
        ] {
            let delta = (redi.len() - field) as i32;
            redi[field..field + 4].copy_from_slice(&delta.to_le_bytes());
            redi.extend_from_slice(name.as_bytes());
            redi.push(0);
        }
        let red2 = br#"<!-- kv3 -->{ m_SpecialDependencies = [{m_CompilerIdentifier="CustomPreprocessor"}, {m_CompilerIdentifier="CompileChoreoSceneFileData"}] }"#;
        for (kind, bytes) in [(*b"REDI", redi.as_slice()), (*b"RED2", red2.as_slice())] {
            let size = bytes.len() as u32;
            let res = Resource {
                bytes,
                file_size: size,
                version: 1,
                blocks: vec![Block {
                    kind,
                    offset: 0,
                    size,
                }],
            };
            assert!(
                matches!(
                    res.binary_data_kind(&mut Budget::default()).unwrap(),
                    Some(BinaryData::Choreography)
                ),
                "{kind:?}"
            );
        }
    }

    fn empty_scene() -> Vec<u8> {
        // One raw v8 scene with no events, actors, curve samples or sound.
        let mut wire = [24i32, 1, 40, 0, 32, 0, 24, 22, 14, 120, 0, 0]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect::<Vec<_>>();
        wire.extend_from_slice(b"a\0bvcd\x08\x04\x03\x02\x01\0\0\0\0\0");
        wire
    }

    #[test]
    fn raw_scene_checks_record_spans_and_preserves_header_fields() {
        let data = empty_scene();
        let tree = read(&data, &mut Budget::default()).unwrap();
        let row = &tree.array("scenes")[0];
        assert_eq!(row.str_field("name"), Some("a"));
        assert_eq!(row.get("crc").and_then(Value::as_u64), Some(0x01020304));
        assert_eq!(row.get("duration").and_then(Value::as_i64), Some(120));
        assert_eq!(row.array("actors"), &[]);
        for end in 0..data.len() {
            assert!(read(&data[..end], &mut Budget::default()).is_err());
        }
        for field in [0, 4, 8, 12, 16, 20, 24, 28, 32, 44] {
            let mut bad = data.clone();
            bad[field..field + 4].copy_from_slice(&i32::MAX.to_le_bytes());
            assert!(read(&bad, &mut Budget::default()).is_err(), "field {field}");
        }
        assert!(read(&data, &mut Budget::new(16)).is_err());
    }

    #[test]
    fn unknown_bvcd_version_and_inconsistent_compressed_size_are_rejected() {
        let mut data = empty_scene();
        data[54] = 255;
        assert!(read(&data, &mut Budget::default()).is_err());
        assert!(unpack(b"LZMA\x01\0\0\0\xff\xff\xff\x7f", &mut Budget::default()).is_err());
    }
}
