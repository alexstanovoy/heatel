//! Older sound events embed KV3 text in NTRO rows. Legacy stacks instead point to
//! self-contained KV1 documents, with operators keyed by their names.

use super::events::MAX_EVENTS;
use crate::bytes::Cursor;
use crate::error::{Result, malformed};
use crate::keyvalues::{self, Kv};
use crate::kv3::{self, Object, Value};
use crate::{Budget, Resource};

pub(super) fn event_data(resource: &Resource, budget: &mut Budget) -> Result<Value> {
    let data = resource
        .data_in(budget)
        .ok_or_else(|| malformed("vsndevts", "missing event dictionary"))??;
    if resource.block(b"NTRO").is_none() || data.get("m_SoundEvents").is_none() {
        return Ok(data);
    }
    let rows = data
        .get("m_SoundEvents")
        .and_then(Value::as_array)
        .ok_or_else(|| malformed("vsndevts", "invalid NTRO event table"))?;
    event_rows(rows, budget)
}

fn event_rows(rows: &[Value], budget: &mut Budget) -> Result<Value> {
    let mut events = dictionary(rows.len(), budget)?;
    for row in rows {
        let name = row
            .str_field("m_SoundName")
            .ok_or_else(|| malformed("vsndevts", "legacy event without its name"))?;
        let operators = row
            .str_field("m_OperatorsKV")
            .ok_or_else(|| malformed("vsndevts", "legacy event without its operators"))?;
        let definition = kv3::parse_text_in(operators.as_bytes(), budget)?.root;
        if definition.as_object().is_none() {
            return Err(malformed("vsndevts", "invalid legacy operator dictionary"));
        }
        events.insert(budget.copy(name)?, definition);
    }
    Ok(Value::Object(events))
}

pub(super) fn stack_data(resource: &Resource, budget: &mut Budget) -> Result<Value> {
    let data = resource
        .block(b"DATA")
        .ok_or_else(|| malformed("vsndstck", "missing DATA"))?;
    if resource.version() == 0 && !kv3::is_kv3(data) && !kv3::is_text(data) {
        return read_stack_table(data, budget);
    }
    resource
        .kv3_in(b"DATA", budget)
        .ok_or_else(|| malformed("vsndstck", "missing DATA"))?
        .map(|doc| doc.root)
}

fn dictionary(count: usize, budget: &mut Budget) -> Result<Object> {
    if count > MAX_EVENTS {
        return Err(malformed("sound definitions", "too many entries"));
    }
    budget.slots::<(String, Value)>(count)?;
    Ok(Object::with_capacity(count))
}

fn read_stack_table(data: &[u8], budget: &mut Budget) -> Result<Value> {
    let mut c = Cursor::new(data, "vsndstck");
    let start = c.offset32()?;
    let count = c.len32()?;
    if start < c.pos() || start > data.len() || count > (data.len() - start) / 8 {
        return Err(malformed("vsndstck", "invalid stack table"));
    }
    c.take(start - c.pos())?;
    let mut stacks = dictionary(count, budget)?;
    for _ in 0..count {
        let name = stack_string(data, &mut c, budget)?;
        let source = stack_string(data, &mut c, budget)?;
        let document = keyvalues::parse_ordered_in(source, budget)?;
        let stack = document
            .get(name)
            .filter(|node| node.block().is_some())
            .ok_or_else(|| malformed("vsndstck", "stack definition has no matching name"))?;
        stacks.insert(budget.copy(name)?, kv_value(stack, budget)?);
    }
    Ok(Value::Object(stacks))
}

fn stack_string<'a>(data: &'a [u8], c: &mut Cursor, budget: &mut Budget) -> Result<&'a str> {
    let start = c
        .rel_offset32_or_none()?
        .and_then(|at| data.get(at..))
        .ok_or_else(|| malformed("vsndstck", "string outside stack table"))?;
    // Shared pointers may name the same long script repeatedly. Bound and charge each scan.
    let limit = start.len().min(1 + (16 << 20)).min(budget.left());
    let bytes = Cursor::new(&start[..limit], "vsndstck").cstr()?;
    budget.charge(bytes.len() + 1)?;
    keyvalues::text(bytes)
}

// The ordered KV1 reader limits this tree to 64 levels.
fn kv_value(value: &Kv, budget: &mut Budget) -> Result<Value> {
    match value {
        Kv::Text(text) => Ok(Value::String(budget.copy(text)?)),
        Kv::Block(_) => {
            let members = value.block().unwrap_or_default();
            budget.slots::<(String, Value)>(members.len())?;
            let mut out = Object::with_capacity(members.len());
            for (key, child) in members {
                out.insert(budget.copy(key)?, kv_value(child, budget)?);
            }
            Ok(Value::Object(out))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ntro_event_decodes_embedded_operators_and_rejects_invalid_rows() {
        let row = |ops: &str| Value::object([("m_SoundName", "line"), ("m_OperatorsKV", ops)]);
        let good = row(r#"{ vsnd_files = ["voice.vsnd"] pitch = "0.75" }"#);
        let dict = event_rows(std::slice::from_ref(&good), &mut Budget::default()).unwrap();
        let event = dict.get("line").unwrap();
        assert_eq!(event.array("vsnd_files")[0].as_str(), Some("voice.vsnd"));
        assert_eq!(event.str_field("pitch"), Some("0.75"));
        for bad in [row("[]"), row("{ broken"), Value::Null] {
            assert!(event_rows(&[bad], &mut Budget::default()).is_err());
        }
        assert!(event_rows(&[good], &mut Budget::new(1)).is_err());
    }

    fn table() -> Vec<u8> {
        let mut data = [8u32, 1, 8, 6]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        data.extend_from_slice(b"x\0x { public { operator_variables { volume { value 1 } } } }\0");
        data
    }

    #[test]
    fn legacy_stack_keeps_operator_variables_and_checks_offsets_and_budget() {
        let data = table();
        let stack = read_stack_table(&data, &mut Budget::default()).unwrap();
        assert_eq!(
            stack
                .get("x")
                .unwrap()
                .get("public")
                .unwrap()
                .get("operator_variables")
                .unwrap()
                .get("volume")
                .unwrap()
                .str_field("value"),
            Some("1")
        );
        for end in 0..data.len() {
            assert!(read_stack_table(&data[..end], &mut Budget::default()).is_err());
        }
        let mut bad = data.clone();
        bad[8..12].copy_from_slice(&i32::MIN.to_le_bytes());
        let error = read_stack_table(&bad, &mut Budget::default()).unwrap_err();
        assert_eq!(error.to_string(), "vsndstck: string outside stack table");
        assert!(read_stack_table(&data, &mut Budget::new(64)).is_err());
    }
}
