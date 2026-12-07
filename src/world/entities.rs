//! A compiled entity lump (`.vents_c`): the map's entities as key/value objects and the lumps
//! it includes (the world layers a game mode switches on).

mod keys;

pub use keys::EntityKeyTable;

use std::borrow::Cow;

use crate::budget::Budget;
use crate::bytes::Cursor;
use crate::error::{Result, malformed};
use crate::kv3::{Object, Value};
use crate::resource::Resource;
use crate::sound::token;

const WHAT: &str = "entity lump";
const MAX_BINARY_FIELDS: usize = 1 << 16;

/// A compiled entity lump (`vents_c`).
pub struct EntityLump {
    /// Each entity's key values (`classname`, `origin`, `angles`, `scales`, `model`, ...)
    /// and its authored Entity I/O records, when present, in the `m_connections` array.
    pub entities: Vec<Value>,
    /// The included lumps' paths (`maps/.../x.vents`, without `_c`).
    pub children: Vec<String>,
}

impl EntityLump {
    /// The lump of `resource` with entities stored as KV3 or version 1 binary key values.
    ///
    /// Known field tokens recover their names. Other tokens are preserved as
    /// `unknown_key_` followed by eight hexadecimal digits.
    pub fn read(resource: &Resource) -> Result<Self> {
        Self::read_in(resource, &mut Budget::named(WHAT))
    }

    /// [`Self::read`] within a caller-supplied budget for DATA and the entity projection.
    pub fn read_in(resource: &Resource, budget: &mut Budget) -> Result<Self> {
        Self::read_in_with_keys_opt(resource, None, budget)
    }

    /// Like [`Self::read`], resolving binary entity key tokens through `keys`.
    pub fn read_with_keys(resource: &Resource, keys: &EntityKeyTable) -> Result<Self> {
        Self::read_in_with_keys(resource, keys, &mut Budget::named(WHAT))
    }

    /// Like [`Self::read_in`], resolving binary entity key tokens through `keys`.
    pub fn read_in_with_keys(
        resource: &Resource,
        keys: &EntityKeyTable,
        budget: &mut Budget,
    ) -> Result<Self> {
        Self::read_in_with_keys_opt(resource, Some(keys), budget)
    }

    fn read_in_with_keys_opt(
        resource: &Resource,
        keys: Option<&EntityKeyTable>,
        budget: &mut Budget,
    ) -> Result<Self> {
        let data = resource
            .data_in(budget)
            .ok_or_else(|| malformed(WHAT, "no DATA"))??;
        Self::from_data_with_keys(data, keys, budget)
    }

    /// Moves the entity values and connections out of a decoded `DATA` block.
    pub(crate) fn from_data(data: Value, budget: &mut Budget) -> Result<Self> {
        Self::from_data_with_keys(data, None, budget)
    }

    /// Moves the entity values and connections out of a decoded `DATA` block, resolving binary
    /// field tokens through `keys` when supplied.
    pub(crate) fn from_data_with_keys(
        mut data: Value,
        keys: Option<&EntityKeyTable>,
        budget: &mut Budget,
    ) -> Result<Self> {
        let rows = take(&mut data, "m_entityKeyValues")
            .and_then(Value::into_array)
            .unwrap_or_default();
        budget.slots::<Value>(rows.len())?;
        let mut entities = Vec::with_capacity(rows.len());
        for row in rows {
            if let Some(entity) = entity_values(row, keys, budget)? {
                entities.push(entity);
            }
        }
        let rows = take(&mut data, "m_childLumps")
            .and_then(Value::into_array)
            .unwrap_or_default();
        budget.slots::<String>(rows.len())?;
        let mut children = Vec::with_capacity(rows.len());
        for child in rows {
            if let Value::String(path) = child.into_unflagged() {
                children.push(path);
            }
        }
        Ok(Self { entities, children })
    }

    /// The models the entities place (`models/.../x.vmdl`, without `_c`), each once, in entity
    /// order: with the world nodes', what the world's textures come from.
    pub fn models(&self) -> Vec<&str> {
        let mut seen = std::collections::HashSet::new();
        self.entities
            .iter()
            .filter_map(|e| e.str_field("model"))
            .filter(|m| !m.is_empty() && seen.insert(*m))
            .collect()
    }
}

fn take(value: &mut Value, key: &str) -> Option<Value> {
    value.as_object_mut()?.remove(key)
}

fn entity_values(
    mut row: Value,
    keys: Option<&EntityKeyTable>,
    budget: &mut Budget,
) -> Result<Option<Value>> {
    let mut values =
        match take(&mut row, "keyValues3Data").and_then(|mut kv3| take(&mut kv3, "values")) {
            Some(values) => values,
            None => {
                let Some(value) = row.get("m_keyValuesData") else {
                    return Ok(None);
                };
                let Some(binary) = binary_payload(value, budget)?.filter(|bytes| !bytes.is_empty())
                else {
                    return Ok(None);
                };
                Value::Object(read_binary(&binary, keys, budget)?)
            }
        };
    let connection_name = "m_connections";
    if let Some(connections) = take(&mut row, connection_name)
        && connections.as_array().is_some_and(|rows| !rows.is_empty())
        && let Some(object) = values.as_object_mut()
    {
        budget.slots::<(String, Value)>(1)?;
        let key = budget.copy(connection_name)?;
        object.reserve_exact(1);
        object.push(key, connections);
    }
    Ok(Some(values))
}

fn binary_payload<'a>(value: &'a Value, budget: &mut Budget) -> Result<Option<Cow<'a, [u8]>>> {
    if let Some(bytes) = value.as_blob() {
        return Ok(Some(Cow::Borrowed(bytes)));
    }
    let Some(items) = value.as_array() else {
        return Ok(None);
    };
    budget.bytes(items.len())?;
    let mut bytes = Vec::with_capacity(items.len());
    for item in items {
        let byte = item
            .as_u64()
            .and_then(|byte| u8::try_from(byte).ok())
            .ok_or_else(|| malformed(WHAT, "m_keyValuesData holds a non-byte value"))?;
        bytes.push(byte);
    }
    Ok(Some(Cow::Owned(bytes)))
}

fn read_binary(bytes: &[u8], keys: Option<&EntityKeyTable>, budget: &mut Budget) -> Result<Object> {
    let mut cursor = Cursor::new(bytes, WHAT);
    let version = cursor.u32()?;
    if version != 1 {
        return Err(malformed(
            WHAT,
            format!("binary key values version {version}"),
        ));
    }
    let fields = cursor.u32()? as usize;
    let attributes = cursor.u32()? as usize;
    if fields
        .checked_add(attributes)
        .is_none_or(|count| count > MAX_BINARY_FIELDS)
    {
        return Err(malformed(
            WHAT,
            format!("more than {MAX_BINARY_FIELDS} binary fields"),
        ));
    }
    // Each field has a hash, type, and at least one byte of payload. Attributes also have a name.
    let minimum = fields
        .checked_mul(9)
        .and_then(|size| size.checked_add(attributes.checked_mul(10)?));
    if minimum.is_none_or(|size| size > cursor.remaining()) {
        return Err(malformed(WHAT, "binary fields exceed the record"));
    }
    budget.slots::<(String, Value)>(fields)?;
    let mut values = Object::with_capacity(fields);
    for _ in 0..fields {
        let hash = cursor.u32()?;
        let key = keys::name(hash, keys, budget)?;
        let value = read_field(&mut cursor, budget)?;
        values.push(key, value);
    }
    // Named CEntityKeyValues attributes are distinct from the entity's properties, as in KV3.
    for _ in 0..attributes {
        let hash = cursor.u32()?;
        let name = std::str::from_utf8(cursor.cstr()?)
            .map_err(|_| malformed(WHAT, "binary attribute name is not UTF-8"))?;
        if token(name) != hash {
            return Err(malformed(
                WHAT,
                "binary attribute name does not match its token",
            ));
        }
        read_field(&mut cursor, budget)?;
    }
    if cursor.remaining() != 0 {
        return Err(malformed(WHAT, "trailing bytes in binary key values"));
    }
    Ok(values)
}

fn read_field(cursor: &mut Cursor<'_>, budget: &mut Budget) -> Result<Value> {
    // Source 2 schemasystem fieldtype_t for the types carried by binary key values.
    let value = match cursor.u32()? {
        0x01 => Value::from(cursor.f32()?),
        0x03 | 0x27 => {
            let vector = [cursor.f32()?, cursor.f32()?, cursor.f32()?];
            budget.slots::<Value>(vector.len())?;
            Value::from(vector)
        }
        0x05 => Value::from(cursor.i32()?),
        0x06 => Value::from(cursor.u8()? != 0),
        0x09 => {
            let color = cursor.array::<4>()?.map(u32::from);
            budget.slots::<Value>(color.len())?;
            Value::from(color)
        }
        0x1a => Value::from(i64::from_le_bytes(cursor.array()?)),
        0x1e => Value::from(budget.text(cursor.cstr()?)?),
        0x21 => Value::from(cursor.u64()?),
        0x22 => Value::from(f64::from_bits(cursor.u64()?)),
        0x25 => Value::from(cursor.u32()?),
        kind => {
            return Err(malformed(
                WHAT,
                format!("unknown binary field type {kind:#x}"),
            ));
        }
    };
    Ok(value)
}
