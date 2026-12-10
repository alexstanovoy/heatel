//! Source 2 version 72 compiled shader containers (`.vcs`). The program and variant
//! tables are KV3. Bytecode groups live after the resource body and are decoded on demand.

mod bytecode;

use crate::error::{Result, malformed};
use crate::kv3::Value;
use crate::{Budget, Error, Resource};

pub use bytecode::{Bytecode, DecodedBytecode, Spirv};

const STATIC_COMBOS: &str = "m_staticComboArray";
const DYNAMIC_COMBOS: &str = "m_dynamicComboArray";
const PARAMETERS: &str = "m_variableDescriptionArray";
const STATIC_IDS: &str = "m_staticComboIDs";
const STATIC_DATA: &str = "m_staticComboData";
const BYTECODE_DATA: &str = "m_byteCodeData";

/// A features file or one program stage. Borrows the bytecode stream and owns the KV3 tables.
pub struct Shader<'a> {
    metadata: Value,
    stream: &'a [u8],
}

/// A feature or combo and its contribution to the encoded combo ID.
#[derive(Clone, Copy, Debug)]
pub struct Combo<'a> {
    /// The feature or combo identifier.
    pub name: &'a str,
    /// The lowest legal value.
    pub minimum: i32,
    /// The highest legal value.
    pub maximum: i32,
    /// The ID increment for one step above the minimum.
    pub stride: u64,
    /// Index into the features file's feature list, when driven by a material feature.
    pub feature_index: Option<usize>,
    /// The on-disk source type. In v72, static source 0 uses the feature value,
    /// 8 compares for equality, and 9 compares for inequality.
    pub source_type: u32,
    /// Comparison operand for feature equality and inequality sources.
    pub comparison: i32,
    /// Labels for the states, when declared.
    pub state_names: &'a [Value],
}

/// A parameter declaration, before resolving the selected variant's bindings.
#[derive(Clone, Copy, Debug)]
pub struct Parameter<'a> {
    /// The parameter identifier as stored.
    pub name: &'a str,
    /// The KV3 declaration, including types, defaults, ranges, expressions and UI fields.
    pub data: &'a Value,
}

impl Parameter<'_> {
    /// The first finite floating-point default component, when present.
    pub fn float_default(&self) -> Option<f32> {
        self.data.array("m_flDefault").first()?.finite_f32()
    }

    /// The first integer default component, when present.
    pub fn int_default(&self) -> Option<i64> {
        self.data.array("m_intDefault").first()?.as_i64()
    }

    /// The four finite floating-point default components, when present.
    pub fn vector_default(&self) -> Option<[f32; 4]> {
        self.data.get("m_flDefault")?.f32_array()
    }

    /// Default input texture path, when declared.
    pub fn texture_default(&self) -> Option<&str> {
        self.data
            .str_field("m_defaultInputTexture")
            .filter(|name| !name.is_empty())
    }
}

/// The logical globals-buffer location for one variant.
#[derive(Clone, Copy, Debug)]
pub struct ConstantBuffer {
    /// Declared size in bytes.
    pub size: u32,
    /// Logical descriptor set on Vulkan.
    pub descriptor_set: u8,
    /// Logical binding slot.
    pub slot: u8,
}

/// One parameter write in the selected variant's layout.
#[derive(Clone, Copy, Debug)]
pub struct Binding<'a> {
    /// The declaration selected by the write.
    pub parameter: Parameter<'a>,
    /// The layout set in the packed variable index.
    pub layout_set: u8,
    /// The packed register location. For ordinary scalar/vector constants this is the
    /// component offset in the material buffer. Resources encode a slot and control byte.
    pub register_offset: u16,
}

/// A single compiled static/dynamic combo pair.
pub struct Variant<'a> {
    /// Logical globals buffer, if the variant uses one.
    pub constant_buffer: Option<ConstantBuffer>,
    /// The selected bytecode entry, when this combo emits code.
    pub bytecode: Option<Bytecode<'a>>,
    /// Variant render-state metadata, when present.
    pub render_state: Option<&'a Value>,
    /// Index into the program's vertex input signatures, when the variant has one.
    pub vertex_input_signature: Option<usize>,
    /// Number of resource and render-state writes before the scalar/vector constants.
    pub first_constant: usize,
    parameters: &'a [Value],
    writes: &'a [Value],
}

impl<'a> Variant<'a> {
    /// The parameter writes in variant order, including resources and render state.
    pub fn bindings(&self) -> impl ExactSizeIterator<Item = Result<Binding<'a>>> + '_ {
        self.writes.iter().map(|write| {
            let packed = unsigned32(write).ok_or_else(|| invalid("packed parameter write"))?;
            let index = (packed >> 16 & 0x0fff) as usize;
            let parameter = self
                .parameters
                .get(index)
                .ok_or_else(|| invalid(format!("parameter write references declaration {index}")))
                .and_then(parameter)?;
            Ok(Binding {
                parameter,
                layout_set: (packed >> 28) as u8,
                register_offset: packed as u16,
            })
        })
    }
}

impl<'a> Shader<'a> {
    /// Reads a version 72 shader's metadata under the default shader metadata budget.
    pub fn parse(bytes: &'a [u8]) -> Result<Self> {
        Self::parse_in(bytes, &mut Budget::with_limit("VCS metadata", 1 << 30))
    }

    /// Reads the resource and the KV3 program metadata within a caller's budget.
    pub fn parse_in(bytes: &'a [u8], budget: &mut Budget) -> Result<Self> {
        let resource = Resource::parse_in(bytes, budget)?;
        if resource.version() != 72 {
            return Err(invalid(format!(
                "unsupported resource version {}",
                resource.version()
            )));
        }
        let metadata = resource
            .kv3_in(b"DATA", budget)
            .ok_or_else(|| invalid("missing DATA block"))??
            .root;
        let shader = Self {
            metadata,
            stream: resource.trailing(),
        };
        let program = shader.program_data();
        if program.as_object().is_none() || program.get(STATIC_COMBOS).is_none() {
            return Err(invalid("missing shader program table"));
        }
        for field in [
            STATIC_COMBOS,
            DYNAMIC_COMBOS,
            PARAMETERS,
            STATIC_IDS,
            STATIC_DATA,
            BYTECODE_DATA,
        ] {
            array(program, field)?;
        }
        if program.array(STATIC_IDS).len() != program.array(STATIC_DATA).len() {
            return Err(invalid(
                "static combo IDs and records have different counts",
            ));
        }
        Ok(shader)
    }

    /// The full features or stage DATA, including authoring modes and combo rules.
    pub fn metadata(&self) -> &Value {
        &self.metadata
    }

    /// The program metadata, nested inside the features header for a features file.
    pub fn program_data(&self) -> &Value {
        self.metadata.get("m_programData").unwrap_or(&self.metadata)
    }

    /// The material features, in feature-index order. Empty for a stage file.
    pub fn features(&self) -> impl ExactSizeIterator<Item = Result<Combo<'_>>> {
        self.metadata
            .get("m_programData")
            .map_or(&[][..], |data| data.array(STATIC_COMBOS))
            .iter()
            .map(combo)
    }

    /// The stage's static combo definitions. Empty for a features file.
    pub fn static_combos(&self) -> impl ExactSizeIterator<Item = Result<Combo<'_>>> {
        self.metadata.array(STATIC_COMBOS).iter().map(combo)
    }

    /// The stage's dynamic combo definitions.
    pub fn dynamic_combos(&self) -> impl ExactSizeIterator<Item = Result<Combo<'_>>> {
        self.program_data().array(DYNAMIC_COMBOS).iter().map(combo)
    }

    /// The parameter declarations in file order.
    pub fn parameters(&self) -> impl ExactSizeIterator<Item = Result<Parameter<'_>>> {
        self.program_data().array(PARAMETERS).iter().map(parameter)
    }

    /// Counts and ranges describe the entire ID space. This lists only compiled static IDs.
    pub fn static_ids(&self) -> impl ExactSizeIterator<Item = Result<u64>> {
        self.program_data().array(STATIC_IDS).iter().map(|id| {
            id.as_u64()
                .ok_or_else(|| invalid("invalid static combo ID"))
        })
    }

    /// Encodes the static combo selection. Unspecified combos use their minimum.
    pub fn static_combo_id(&self, state: impl FnMut(&Combo<'_>) -> Option<i32>) -> Result<u64> {
        combo_id(self.static_combos(), state)
    }

    /// Encodes the dynamic combo selection. Unspecified combos use their minimum.
    pub fn dynamic_combo_id(&self, state: impl FnMut(&Combo<'_>) -> Option<i32>) -> Result<u64> {
        combo_id(self.dynamic_combos(), state)
    }

    /// Resolves the exact pair of IDs. IDs that were omitted by the compiler return an error.
    pub fn variant(&self, static_id: u64, dynamic_id: u64) -> Result<Variant<'_>> {
        let program = self.program_data();
        let mut static_index = None;
        for (index, id) in self.static_ids().enumerate() {
            if id? == static_id {
                static_index = Some(index);
                break;
            }
        }
        let record = &program.array(STATIC_DATA)
            [static_index.ok_or_else(|| invalid(format!("static combo {static_id} is absent")))?];
        let bytecode_indices = array(record, "m_byteCodeIndex")?;
        let index = dynamic_index(record, bytecode_indices.len(), static_id, dynamic_id)?;
        let bytecode = Bytecode::select(
            self.stream,
            program.array(BYTECODE_DATA),
            record,
            &bytecode_indices[index],
        )?;
        let (writes, first_constant) = variable_writes(record, index)?;
        let render_state = array(record, "m_dynamicComboRenderState")?.get(index);
        let vertex_input_signature = array(record, "m_vsInputSignatureIndexArray")?
            .get(index)
            .and_then(Value::as_usize);
        Ok(Variant {
            constant_buffer: constant_buffer(record, index)?,
            bytecode,
            render_state,
            vertex_input_signature,
            first_constant,
            parameters: program.array(PARAMETERS),
            writes,
        })
    }
}

fn combo(data: &Value) -> Result<Combo<'_>> {
    let name = data
        .str_field("m_szName")
        .filter(|name| !name.is_empty())
        .ok_or_else(|| invalid("combo has no name"))?;
    let minimum = int32(data, "m_nMin")?;
    let maximum = int32(data, "m_nMax")?;
    let stride = data
        .get("m_nComboIndexValue")
        .and_then(Value::as_u64)
        .ok_or_else(|| invalid(format!("invalid stride for combo {name}")))?;
    if maximum < minimum || (minimum != maximum && stride == 0) {
        return Err(invalid(format!("invalid range or stride for combo {name}")));
    }
    Ok(Combo {
        name,
        minimum,
        maximum,
        stride,
        feature_index: data.get("m_iFeatureIndex").and_then(Value::as_usize),
        source_type: data
            .get("m_shaderComboSourceType")
            .and_then(unsigned32)
            .unwrap_or(0),
        comparison: data
            .get("m_nCompareValue")
            .map_or(Ok(0), |_| int32(data, "m_nCompareValue"))?,
        state_names: array(data, "m_stringArray")?,
    })
}

fn combo_id<'a>(
    combos: impl Iterator<Item = Result<Combo<'a>>>,
    mut state: impl FnMut(&Combo<'_>) -> Option<i32>,
) -> Result<u64> {
    let mut id = 0u64;
    for combo in combos {
        let combo = combo?;
        let value = state(&combo).unwrap_or(combo.minimum);
        if !(combo.minimum..=combo.maximum).contains(&value) {
            return Err(invalid(format!(
                "{}={value} outside {}..={}",
                combo.name, combo.minimum, combo.maximum
            )));
        }
        let steps = u64::from(value.abs_diff(combo.minimum));
        id = steps
            .checked_mul(combo.stride)
            .and_then(|term| id.checked_add(term))
            .ok_or_else(|| invalid(format!("combo ID overflows at {}", combo.name)))?;
    }
    Ok(id)
}

fn parameter(data: &Value) -> Result<Parameter<'_>> {
    let name = data
        .str_field("m_szName")
        .filter(|name| !name.is_empty())
        .ok_or_else(|| invalid("parameter declaration has no name"))?;
    Ok(Parameter { name, data })
}

fn dynamic_index(record: &Value, count: usize, static_id: u64, requested: u64) -> Result<usize> {
    let ids = array(record, "m_dynamicComboIDs")?;
    if !ids.is_empty() && ids.len() != count {
        return Err(invalid(format!(
            "static combo {static_id} has mismatched dynamic IDs and states"
        )));
    }
    let result = if ids.is_empty() {
        usize::try_from(requested)
            .ok()
            .filter(|&index| index < count)
    } else {
        ids.iter().position(|id| id.as_u64() == Some(requested))
    };
    result.ok_or_else(|| {
        invalid(format!(
            "dynamic combo {requested} is absent from static combo {static_id}"
        ))
    })
}

fn variable_writes(record: &Value, index: usize) -> Result<(&[Value], usize)> {
    let refs = array(record, "m_dynamicComboVarsRef")?;
    let Some(reference) = refs.get(index) else {
        if !refs.is_empty() {
            return Err(invalid("missing dynamic combo parameter layout"));
        }
        let Some(all) = record.get("m_allVars") else {
            return Ok((&[], 0));
        };
        let writes = array(all, "m_indexAndRegisterOffsetArray")?;
        return Ok((writes, first_constant(all, writes.len())?));
    };
    let writes = array(record, "m_dynamicComboVars")?;
    let count = length(reference, "m_indexAndRegisterOffsetCount")?;
    let start = int32(reference, "m_indexAndRegisterOffsetStart")?.max(0) as usize;
    let selected = start
        .checked_add(count)
        .and_then(|end| writes.get(start..end))
        .ok_or_else(|| invalid("dynamic parameter write range is outside the write table"))?;
    Ok((selected, first_constant(reference, count)?))
}

fn first_constant(layout: &Value, count: usize) -> Result<usize> {
    let first = int32(layout, "m_nFirstConstantElement")?;
    if first == -1 {
        return Ok(count);
    }
    usize::try_from(first)
        .ok()
        .filter(|&first| first <= count)
        .ok_or_else(|| invalid("first constant is outside the parameter write sequence"))
}

fn constant_buffer(record: &Value, index: usize) -> Result<Option<ConstantBuffer>> {
    let Some(binding) = array(record, "m_constantBufferBindingArray")?.get(index) else {
        return Ok(None);
    };
    let [slot, descriptor_set] = binding
        .as_u64()
        .and_then(|value| u16::try_from(value).ok())
        .ok_or_else(|| invalid("invalid globals buffer binding"))?
        .to_le_bytes();
    if slot == u8::MAX {
        return Ok(None);
    }
    let size = record
        .get("m_nConstantBufferSize")
        .and_then(unsigned32)
        .ok_or_else(|| invalid("invalid globals buffer size"))?;
    Ok(Some(ConstantBuffer {
        size,
        descriptor_set,
        slot,
    }))
}

fn array<'a>(data: &'a Value, field: &str) -> Result<&'a [Value]> {
    data.get(field).map_or(Ok(&[]), |value| {
        value
            .as_array()
            .ok_or_else(|| invalid(format!("{field} is not an array")))
    })
}

fn unsigned32(value: &Value) -> Option<u32> {
    u32::try_from(value.as_u64()?).ok()
}

fn int32(data: &Value, field: &str) -> Result<i32> {
    data.get(field)
        .and_then(Value::as_i64)
        .and_then(|value| i32::try_from(value).ok())
        .ok_or_else(|| invalid(format!("invalid or missing {field}")))
}

fn length(data: &Value, field: &str) -> Result<usize> {
    data.get(field)
        .and_then(Value::as_usize)
        .ok_or_else(|| invalid(format!("invalid or missing {field}")))
}

fn invalid(detail: impl Into<String>) -> Error {
    malformed("VCS", detail)
}
