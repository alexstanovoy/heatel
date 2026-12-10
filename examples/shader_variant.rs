//! Extracts a selected Source 2 Vulkan variant and its parameter layout.

use heatel::kv3::Value;
use heatel::material::{MaterialParameter, Source2Material, shader_stem};
use heatel::shader::{Combo, Shader};
use heatel::{Budget, DirSource, Error, Resource, Vpk};
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const USAGE: &str = "usage: shader_variant <game mod dir> <material.vmat_c or shader.vfx> \
<features|vs|ps|psrs|gs|cs|rtx|ms> <output prefix> [--mode NAME] \
[--dictionary FILE | --dictionary-source ENGINE_LIBRARY] [COMBO=VALUE ...]";

#[derive(Default)]
struct Options {
    mode: Option<String>,
    dictionary: Option<PathBuf>,
    dictionary_source: Option<PathBuf>,
    states: BTreeMap<String, i32>,
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [game, input, stage, output, args @ ..] = &args[..] else {
        return Err(USAGE.into());
    };
    if !matches!(
        stage.as_str(),
        "features" | "vs" | "ps" | "psrs" | "gs" | "cs" | "rtx" | "ms"
    ) {
        return Err(USAGE.into());
    }
    let options = Options::parse(args)?;
    let game = Path::new(game);
    let material = input
        .ends_with(".vmat_c")
        .then(|| material(game, input))
        .transpose()?;
    let name = shader_stem(
        material
            .as_ref()
            .map_or(input.as_str(), Source2Material::shader_name),
    );
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return Err(format!("invalid shader name {name:?}").into());
    }
    let features_bytes = shader_file(game, name, "features")?;
    let features = Shader::parse(&features_bytes)?;
    let output = Path::new(output);
    if stage == "features" {
        return write_json(
            output,
            &json!({ "shader": name, "features": features.metadata() }),
        );
    }
    let stage_bytes = shader_file(game, name, stage)?;
    let shader = Shader::parse(&stage_bytes)?;
    extract(
        output,
        name,
        stage,
        &shader,
        &features,
        material.as_ref(),
        &options,
    )
}

impl Options {
    fn parse(args: &[String]) -> Result<Self> {
        let mut options = Self::default();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--mode" => options.mode = Some(args.next().ok_or(USAGE)?.clone()),
                "--dictionary" => options.dictionary = Some(args.next().ok_or(USAGE)?.into()),
                "--dictionary-source" => {
                    options.dictionary_source = Some(args.next().ok_or(USAGE)?.into())
                }
                _ => {
                    let (name, value) = arg.split_once('=').ok_or(USAGE)?;
                    options.states.insert(name.into(), value.parse()?);
                }
            }
        }
        if options.dictionary.is_some() && options.dictionary_source.is_some() {
            return Err("choose one dictionary input".into());
        }
        Ok(options)
    }
}

fn read_limited(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(format!("{} exceeds {limit} bytes", path.display()).into());
    }
    Ok(bytes)
}

fn material(game: &Path, input: &str) -> Result<Source2Material> {
    let bytes = if Path::new(input).is_file() {
        read_limited(Path::new(input), 16 << 20)?
    } else {
        let source = DirSource::new(game);
        Vpk::open(&source, "pak01_dir.vpk")?.read_file(&source, input)?
    };
    Ok(Source2Material::read(
        &Resource::parse(&bytes)?,
        &mut Budget::default(),
    )?)
}

fn shader_file(game: &Path, name: &str, stage: &str) -> Result<Vec<u8>> {
    let path = format!("shaders/vfx/{name}_vulkan_50_{stage}.vcs");
    let core = game.with_file_name("core");
    for mount in [game, core.as_path()] {
        if !mount.join("shaders_vulkan_dir.vpk").is_file() {
            continue;
        }
        let source = DirSource::new(mount);
        let pack = Vpk::open(&source, "shaders_vulkan_dir.vpk")?;
        if let Some(entry) = pack.get(&path) {
            return Ok(pack.read(&source, entry)?);
        }
    }
    Err(Error::NotFound(path).into())
}

fn static_states<'a>(
    shader: &'a Shader<'_>,
    features: &'a Shader<'_>,
    material: Option<&Source2Material>,
    options: &Options,
) -> Result<BTreeMap<&'a str, i32>> {
    let features_list = features.features().collect::<heatel::Result<Vec<_>>>()?;
    let mode_settings = match options.mode.as_deref() {
        None => &[][..],
        Some(mode) => items(features.metadata(), "m_modeArray")
            .iter()
            .find(|entry| entry.get("m_szName").and_then(Value::as_str) == Some(mode))
            .ok_or_else(|| format!("shader has no mode named {mode}"))?
            .get("m_staticComboSettings")
            .and_then(Value::as_array)
            .unwrap_or_default(),
    };
    let mut states = BTreeMap::new();
    for combo in shader.static_combos() {
        let combo = combo?;
        let mode = mode_settings
            .iter()
            .find(|setting| {
                setting.get("m_szStaticCombo").and_then(Value::as_str) == Some(combo.name)
            })
            .and_then(|setting| setting.get("m_nValue"))
            .and_then(Value::as_i64)
            .and_then(|value| i32::try_from(value).ok());
        let feature = combo
            .feature_index
            .and_then(|index| features_list.get(index));
        let feature_value = feature
            .map(|feature| {
                let authored = material
                    .and_then(|material| material.int(feature.name))
                    .map(i32::try_from)
                    .transpose()?;
                Ok::<_, Box<dyn std::error::Error>>(authored.unwrap_or(feature.minimum))
            })
            .transpose()?;
        let value = options
            .states
            .get(combo.name)
            .copied()
            .or(mode)
            .or_else(|| feature_value.and_then(|value| feature_state(combo, value)))
            .unwrap_or(combo.minimum);
        states.insert(combo.name, value);
    }
    Ok(states)
}

fn feature_state(combo: Combo<'_>, value: i32) -> Option<i32> {
    match combo.source_type {
        0 => Some(value),
        8 => Some(i32::from(value == combo.comparison)),
        9 => Some(i32::from(value != combo.comparison)),
        _ => None,
    }
}

fn extract(
    output: &Path,
    name: &str,
    stage: &str,
    shader: &Shader<'_>,
    features: &Shader<'_>,
    material: Option<&Source2Material>,
    options: &Options,
) -> Result<()> {
    let static_states = static_states(shader, features, material, options)?;
    let dynamic_states = shader
        .dynamic_combos()
        .map(|combo| {
            let combo = combo?;
            Ok((
                combo.name,
                options
                    .states
                    .get(combo.name)
                    .copied()
                    .unwrap_or(combo.minimum),
            ))
        })
        .collect::<heatel::Result<BTreeMap<_, _>>>()?;
    for name in options.states.keys() {
        if !static_states.contains_key(name.as_str()) && !dynamic_states.contains_key(name.as_str())
        {
            return Err(format!("unknown {stage} combo {name}").into());
        }
    }
    let static_id = shader.static_combo_id(|combo| static_states.get(combo.name).copied())?;
    let dynamic_id = shader.dynamic_combo_id(|combo| dynamic_states.get(combo.name).copied())?;
    let variant = shader.variant(static_id, dynamic_id)?;
    let authored: BTreeMap<_, _> = material
        .into_iter()
        .flat_map(Source2Material::parameters)
        .collect();
    let bindings = variant
        .bindings()
        .enumerate()
        .map(|(index, binding)| {
            let binding = binding?;
            let parameter = binding.parameter;
            Ok(json!({
                "name": parameter.name,
                "layout_set": binding.layout_set,
                "register_offset": binding.register_offset,
                "constant": index >= variant.first_constant,
                "authored": authored.get(parameter.name).map(parameter_json),
                "declaration": parameter.data,
            }))
        })
        .collect::<heatel::Result<Vec<_>>>()?;
    let globals = variant.constant_buffer.map(|buffer| {
        json!({
            "size": buffer.size, "descriptor_set": buffer.descriptor_set, "slot": buffer.slot,
        })
    });
    let mut layout = json!({
        "shader": name, "stage": stage, "mode": options.mode,
        "static_id": static_id, "dynamic_id": dynamic_id,
        "static_combos": static_states, "dynamic_combos": dynamic_states,
        "constant_buffer": globals, "bindings": bindings,
        "render_state": variant.render_state,
        "vertex_input_signature": variant.vertex_input_signature,
    });
    if let Some(bytecode) = variant.bytecode {
        let dictionary = bytecode
            .dictionary_id()?
            .map(|id| options.dictionary(id))
            .transpose()?;
        let decoded = bytecode.decode(dictionary.as_deref(), &mut Budget::default())?;
        let spirv = decoded.spirv()?;
        layout["bytecode"] = json!({"hash": bytecode.hash, "vulkan_version": spirv.version});
        std::fs::write(output.with_extension("spv"), spirv.bytes)?;
    }
    write_json(output, &layout)
}

fn parameter_json(value: &MaterialParameter<'_>) -> Json {
    match value {
        MaterialParameter::Int(value) => json!(value),
        MaterialParameter::Float(value) => json!(value),
        MaterialParameter::Vector(value) => json!(value),
        MaterialParameter::String(value) | MaterialParameter::Texture(value) => json!(value),
        MaterialParameter::Dynamic(bytes) | MaterialParameter::DynamicTexture(bytes) => {
            json!({ "expression": bytes })
        }
        _ => Json::Null,
    }
}

impl Options {
    fn dictionary(&self, id: u32) -> Result<Vec<u8>> {
        if let Some(path) = &self.dictionary {
            return read_limited(path, 256 << 10);
        }
        let binary = self.dictionary_source.as_ref().ok_or_else(|| {
            format!(
                "Zstandard dictionary {id:08x} required. Pass --dictionary or --dictionary-source"
            )
        })?;
        let bytes = read_limited(binary, 128 << 20)?;
        let mut signature = [0x37, 0xa4, 0x30, 0xec, 0, 0, 0, 0];
        signature[4..].copy_from_slice(&id.to_le_bytes());
        // The v72 engine's embedded dictionaries occupy 64 KiB each.
        let dictionary = bytes
            .windows(64 << 10)
            .find(|window| window.starts_with(&signature))
            .ok_or_else(|| format!("{} has no Zstandard dictionary {id:08x}", binary.display()))?;
        Ok(dictionary.to_vec())
    }
}

fn write_json(output: &Path, layout: &Json) -> Result<()> {
    let path = output.with_extension("json");
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    serde_json::to_writer_pretty(file, layout)?;
    Ok(())
}

fn items<'a>(object: &'a Value, key: &str) -> &'a [Value] {
    object
        .get(key)
        .and_then(Value::as_array)
        .unwrap_or_default()
}
