//! A material (`.vmat_c`, KV3 or NTRO): its shader and parameters.

use serde_json::{Map, Value as Json, json};

use crate::error::{Result, malformed};
use crate::kv3::Value;

/// Most parameters of one kind a material may have; Dota's have up to 26.
const MAX_PARAMS: usize = 1024;
/// Most bytes of names and texts a material may have; Dota's have a few kilobytes.
const MAX_TEXT: usize = 256 << 10;
const DYNAMIC_TABLES: [(&str, &str); 2] = [
    ("m_dynamicParams", "DynamicParams"),
    ("m_dynamicTextureParams", "DynamicTextureParams"),
];

/// A material's shader and parameters, each list in file order with a name's last value at its
/// first place (as a dictionary filled in file order holds them).
pub struct Material {
    /// The material's path (`materials/.../x.vmat`).
    pub path: String,
    /// The file name without extension, as the glTF material's name.
    pub name: String,
    /// The shader (`hero.vfx`, `multiblend.vfx`, ...).
    pub shader: String,
    /// Integer parameters (`F_ALPHA_TEST`, ...).
    pub ints: Vec<(String, i64)>,
    /// Float parameters.
    pub floats: Vec<(String, f32)>,
    /// Vector parameters.
    pub vectors: Vec<(String, [f32; 4])>,
    /// Texture parameters and their textures (`materials/.../x.vtex`, without `_c`).
    pub textures: Vec<(String, String)>,
    /// The material's parameters as `extras.vmat`, including authored dynamic expressions.
    pub extras: Json,
}

/// How a material's alpha is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Alpha {
    /// Alpha ignored.
    Opaque,
    /// Alpha tested against a cutoff.
    Mask,
    /// Alpha blended.
    Blend,
}

impl Material {
    /// Reads the material `path` (`materials/.../x.vmat`) from its decoded `DATA`. One with
    /// more parameters or text than any material has is an error: every glTF material made of
    /// it (one per tint) carries all of them.
    pub fn from_vmat(path: &str, data: &Value) -> Result<Self> {
        let file = path.rsplit('/').next().unwrap_or(path);
        let mut text = path.len();
        for (list, value) in LISTS
            .into_iter()
            .chain(DYNAMIC_TABLES.map(|(list, _)| (list, "m_value")))
        {
            let count = data.array(list).len();
            if count > MAX_PARAMS {
                return Err(malformed("material", format!("{path}: {count} {list}")));
            }
            for (key, value) in param_entries(data, list, value) {
                let items = value.as_array().map_or(0, <[Value]>::len);
                let bytes = value.as_blob().map_or(0, <[u8]>::len);
                text = text
                    .saturating_add(key.len())
                    .saturating_add(value.as_str().map_or(0, str::len))
                    .saturating_add(8usize.saturating_mul(items))
                    .saturating_add(4usize.saturating_mul(bytes));
            }
        }
        let shader = data.str_field("m_shaderName");
        text = text.saturating_add(shader.map_or(0, str::len));
        if text > MAX_TEXT {
            return Err(malformed(
                "material",
                format!("{path}: {text} bytes of text"),
            ));
        }
        Ok(Self {
            path: path.to_owned(),
            name: file.trim_end_matches(".vmat").to_owned(),
            shader: shader.unwrap_or_default().to_owned(),
            ints: dictionary(params(data, "m_intParams", "m_nValue"), Value::as_i64),
            floats: dictionary(
                params(data, "m_floatParams", "m_flValue"),
                Value::as_f32_unfiltered,
            ),
            vectors: dictionary(params(data, "m_vectorParams", "m_value"), |v| {
                let items = v.as_array()?;
                Some(std::array::from_fn(|i| {
                    items
                        .get(i)
                        .and_then(Value::as_f32_unfiltered)
                        .unwrap_or(0.0)
                }))
            }),
            textures: dictionary(params(data, "m_textureParams", "m_pValue"), |v| {
                v.as_str().map(str::to_owned)
            }),
            extras: extras(path, data),
        })
    }

    /// About the bytes the material's glTF form takes: its texts twice (its parameters and
    /// their extras copy) and some for each parameter.
    pub(crate) fn json_size(&self) -> usize {
        let params = self.ints.len() + self.floats.len() + self.vectors.len();
        let names: usize = (self.ints.iter().map(|(k, _)| k.len()))
            .chain(self.floats.iter().map(|(k, _)| k.len()))
            .chain(self.vectors.iter().map(|(k, _)| k.len()))
            .chain(self.textures.iter().map(|(k, v)| k.len() + v.len()))
            .sum();
        let dynamic: usize = DYNAMIC_TABLES
            .iter()
            .filter_map(|(_, name)| self.extras[*name].as_object())
            .flat_map(|rows| rows.iter())
            .map(|(name, value)| 6 * name.len() + 4 * value.as_array().map_or(0, Vec::len) + 8)
            .sum();
        2 * (self.path.len() + self.shader.len() + names)
            + 64 * (params + self.textures.len())
            + 1024
            + dynamic
    }

    /// The integer parameter `key`, 0 when unset.
    pub fn int(&self, key: &str) -> i64 {
        find(&self.ints, key).copied().unwrap_or(0)
    }

    /// The float parameter `key`, if set.
    pub fn float(&self, key: &str) -> Option<f32> {
        find(&self.floats, key).copied()
    }

    /// The vector parameter `key`, if set.
    pub fn vector(&self, key: &str) -> Option<[f32; 4]> {
        find(&self.vectors, key).copied()
    }
}

/// The parameter lists and the key of their values.
const LISTS: [(&str, &str); 4] = [
    ("m_intParams", "m_nValue"),
    ("m_floatParams", "m_flValue"),
    ("m_vectorParams", "m_value"),
    ("m_textureParams", "m_pValue"),
];

fn find<'a, T>(list: &'a [(String, T)], key: &str) -> Option<&'a T> {
    list.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// `(name, value)` pairs, each name once: at its first place, with its last value.
fn dictionary<T>(
    pairs: Vec<(String, &Value)>,
    convert: impl Fn(&Value) -> Option<T>,
) -> Vec<(String, T)> {
    let mut out: Vec<(String, T)> = Vec::new();
    for (key, value) in pairs {
        let Some(value) = convert(value) else {
            continue;
        };
        match out.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = value,
            None => out.push((key, value)),
        }
    }
    out
}

/// `(name, value)` pairs of one of the material's parameter lists, in file order.
fn params<'a>(data: &'a Value, list: &str, value: &str) -> Vec<(String, &'a Value)> {
    param_entries(data, list, value)
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
}

pub(super) fn param_entries<'a>(
    data: &'a Value,
    list: &str,
    value: &str,
) -> impl DoubleEndedIterator<Item = (&'a str, &'a Value)> {
    data.array(list)
        .iter()
        .filter_map(move |p| Some((p.str_field("m_name")?, p.get(value)?)))
}

fn extras(path: &str, data: &Value) -> Json {
    let list = |name: &str, value: &str, convert: fn(&Value) -> Json| -> Json {
        let mut map = Map::new();
        for (key, v) in params(data, name, value) {
            map.insert(key, convert(v));
        }
        Json::Object(map)
    };
    let mut extras = json!({
        "Name": path,
        "ShaderName": data.str_field("m_shaderName").unwrap_or_default(),
        "IntParams": list("m_intParams", "m_nValue", |v| json!(v.as_i64())),
        "FloatParams": list("m_floatParams", "m_flValue", |v| json!(v.as_f64())),
        "VectorParams": list("m_vectorParams", "m_value", |v| {
            json!(v.slice().iter().map(Value::as_f64).collect::<Vec<_>>())
        }),
        "TextureParams": list("m_textureParams", "m_pValue", |v| json!(v.as_str())),
    });
    for (source, target) in DYNAMIC_TABLES {
        let expressions: Map<String, Json> = param_entries(data, source, "m_value")
            .filter_map(|(key, value)| Some((key.to_owned(), json!(value.as_blob()?))))
            .collect();
        if !expressions.is_empty() {
            extras[target] = Json::Object(expressions);
        }
    }
    extras
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn material_parameters_narrow_to_stable_nan_bits() {
        let nan = Value::Float(f64::from_bits(0xfff8_1234_0000_0000));
        let data = Value::object([
            (
                "m_floatParams",
                Value::from([Value::object([
                    ("m_name", Value::from("scalar")),
                    ("m_flValue", nan.clone()),
                ])]),
            ),
            (
                "m_vectorParams",
                Value::from([Value::object([
                    ("m_name", Value::from("vector")),
                    ("m_value", Value::from([nan, Value::from(-0.0)])),
                ])]),
            ),
        ]);
        let material = Material::from_vmat("surface.vmat", &data).unwrap();
        assert_eq!(material.float("scalar").unwrap().to_bits(), 0x7fc0_0000);
        assert_eq!(
            material.vector("vector").unwrap().map(f32::to_bits),
            [0x7fc0_0000, 0x8000_0000, 0, 0]
        );
    }
}
