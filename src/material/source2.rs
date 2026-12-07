//! Authored material parameters, including values outside the glTF material model.

use crate::error::{Result, malformed};
use crate::kv3::Value;
use crate::{Budget, Resource};

use super::vmat::param_entries;

/// The authored `DATA` of a compiled Source 2 material.
#[derive(Clone, Debug, PartialEq)]
pub struct Source2Material {
    data: Value,
}

/// One value in a material's parameter or attribute table.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum MaterialParameter<'a> {
    /// An integer, including shader switches stored as integers.
    Int(i64),
    /// A shader scalar.
    Float(f32),
    /// A four-component vector, including constant values for texture inputs.
    Vector([f32; 4]),
    /// A texture resource path.
    Texture(&'a str),
    /// An authored string.
    String(&'a str),
    /// Compiled dynamic parameter expression bytes.
    Dynamic(&'a [u8]),
    /// Compiled dynamic texture expression bytes.
    DynamicTexture(&'a [u8]),
}

type DecodeParameter = for<'a> fn(&'a Value) -> Option<MaterialParameter<'a>>;

const PARAMETERS: &[(&str, &str, DecodeParameter)] = &[
    ("m_intParams", "m_nValue", int),
    ("m_floatParams", "m_flValue", float),
    ("m_vectorParams", "m_value", vector),
    ("m_textureParams", "m_pValue", texture),
    ("m_dynamicParams", "m_value", |v| {
        v.as_blob().map(MaterialParameter::Dynamic)
    }),
    ("m_dynamicTextureParams", "m_value", |v| {
        v.as_blob().map(MaterialParameter::DynamicTexture)
    }),
];

const ATTRIBUTES: &[(&str, &str, DecodeParameter)] = &[
    ("m_intAttributes", "m_nValue", int),
    ("m_floatAttributes", "m_flValue", float),
    ("m_vectorAttributes", "m_value", vector),
    ("m_textureAttributes", "m_pValue", texture),
    ("m_stringAttributes", "m_value", |v| {
        v.as_str().map(MaterialParameter::String)
    }),
];

fn int(value: &Value) -> Option<MaterialParameter<'_>> {
    value.as_i64().map(MaterialParameter::Int)
}

fn float(value: &Value) -> Option<MaterialParameter<'_>> {
    value.finite_f32().map(MaterialParameter::Float)
}

fn vector(value: &Value) -> Option<MaterialParameter<'_>> {
    value.f32_array().map(MaterialParameter::Vector)
}

fn texture(value: &Value) -> Option<MaterialParameter<'_>> {
    value.as_str().map(MaterialParameter::Texture)
}

impl Source2Material {
    /// Reads the material's KV3 or NTRO `DATA` within the caller's budget.
    pub fn read(resource: &Resource, budget: &mut Budget) -> Result<Self> {
        let data = resource
            .data_in(budget)
            .ok_or_else(|| malformed("material", "no KV3 or NTRO DATA block"))??;
        Self::from_vmat(data)
    }

    /// Takes ownership of decoded material `DATA` with a shader name.
    pub fn from_vmat(data: Value) -> Result<Self> {
        if data.str_field("m_shaderName").is_none_or(str::is_empty) {
            return Err(malformed("material", "missing m_shaderName"));
        }
        Ok(Self { data })
    }

    /// The original decoded material data, including any extra fields.
    pub fn data(&self) -> &Value {
        &self.data
    }

    /// The exact shader name as stored in the resource.
    pub fn shader_name(&self) -> &str {
        self.data.str_field("m_shaderName").unwrap_or_default()
    }

    /// The material resource name as stored in the file.
    pub fn material_name(&self) -> Option<&str> {
        self.data.str_field("m_materialName")
    }

    /// All typed shader parameters, in table and file order, including repeated names.
    pub fn parameters(&self) -> impl Iterator<Item = (&str, MaterialParameter<'_>)> {
        self.entries(PARAMETERS)
    }

    /// All typed material attributes, in table and file order.
    pub fn attributes(&self) -> impl Iterator<Item = (&str, MaterialParameter<'_>)> {
        self.entries(ATTRIBUTES)
    }

    /// Attribute names the shader uses at render time.
    pub fn render_attributes_used(&self) -> impl Iterator<Item = &str> {
        self.data
            .array("m_renderAttributesUsed")
            .iter()
            .filter_map(Value::as_str)
    }

    /// All authored texture slots in file order, including repeated names.
    pub fn textures(&self) -> impl DoubleEndedIterator<Item = (&str, &str)> {
        param_entries(&self.data, "m_textureParams", "m_pValue")
            .filter_map(|(key, value)| Some((key, value.as_str()?)))
    }

    /// A texture slot's last path.
    pub fn texture(&self, name: &str) -> Option<&str> {
        self.textures()
            .rfind(|(key, _)| *key == name)
            .map(|(_, value)| value)
    }

    /// An integer parameter's last value.
    pub fn int(&self, name: &str) -> Option<i64> {
        self.parameter(name, "m_intParams", "m_nValue", Value::as_i64)
    }

    /// A float parameter's last finite value.
    pub fn float(&self, name: &str) -> Option<f32> {
        self.parameter(name, "m_floatParams", "m_flValue", Value::finite_f32)
    }

    /// The last finite scalar for a name, accepting integer storage when no float is present.
    pub fn scalar(&self, name: &str) -> Option<f32> {
        self.float(name)
            .or_else(|| self.int(name).map(|n| n as f32))
    }

    /// A vector parameter's last finite value.
    pub fn vector(&self, name: &str) -> Option<[f32; 4]> {
        self.parameter(name, "m_vectorParams", "m_value", Value::f32_array)
    }

    /// A shader switch as a boolean, with `None` for an unauthored switch.
    pub fn flag(&self, name: &str) -> Option<bool> {
        self.int(name).map(|n| n != 0)
    }

    fn entries(
        &self,
        lists: &'static [(&str, &str, DecodeParameter)],
    ) -> impl Iterator<Item = (&str, MaterialParameter<'_>)> {
        lists.iter().flat_map(|&(list, field, decode)| {
            param_entries(&self.data, list, field)
                .filter_map(move |(name, value)| Some((name, decode(value)?)))
        })
    }

    fn parameter<'a, T>(
        &'a self,
        name: &str,
        list: &str,
        field: &str,
        decode: impl Fn(&'a Value) -> Option<T>,
    ) -> Option<T> {
        param_entries(&self.data, list, field)
            .rev()
            .filter(|(key, _)| *key == name)
            .find_map(|(_, value)| decode(value))
    }
}
