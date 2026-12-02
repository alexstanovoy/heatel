//! Stable representations for readers that return data structures. Lists retain their public
//! iteration order, including repeated keys. Float bits preserve signed zero and exact values.

use heatel::export::ExportedTexture;
use heatel::keyvalues::Kv;
use heatel::kv3::{ArrayEncoding, BinaryFlag, Flag, Value};
use heatel::material::Pack;
use heatel::panorama::{self, Layout, Panel, Script, Stylesheet};
use heatel::particle::{Snapshot, StreamValues, System};
use heatel::physics::{CornerStore, Physics};
use heatel::sound::Sound;
use heatel::texture::Role;
use heatel::{Budget, Resource, Vpk};
use serde_json::{Value as Json, json};

pub(super) fn bytes(json: Json) -> Vec<u8> {
    serde_json::to_vec(&json).expect("canonical JSON")
}

pub(super) fn rows<T>(items: &[T], row: impl FnMut(&T) -> Json) -> Vec<Json> {
    items.iter().map(row).collect()
}

pub(super) fn ordered_kv1(node: &Kv) -> Json {
    let Some(items) = node.block() else {
        return json!(node.as_str().expect("KV1 text"));
    };
    json!(
        items
            .iter()
            .enumerate()
            .map(|(index, (key, value))| {
                json!([
                    key,
                    node.conditions(index).collect::<Vec<_>>(),
                    ordered_kv1(value)
                ])
            })
            .collect::<Vec<_>>()
    )
}

pub(super) fn kv3(node: &Value) -> Json {
    match node {
        Value::Null => Json::Null,
        Value::Bool(value) => json!(value),
        Value::Int(value) => json!(["int", value]),
        Value::UInt(value) => json!(["uint", value]),
        Value::Float(value) => json!(["float", value.to_bits()]),
        Value::String(value) => json!(value),
        Value::Blob(value) => json!(["blob", value]),
        Value::Array(items) => json!(["array", rows(items, kv3)]),
        Value::TypedArray {
            encoding,
            element,
            items,
        } => {
            let encoding = match encoding {
                ArrayEncoding::Length32 => "length32",
                ArrayEncoding::Length8 => "length8",
                ArrayEncoding::Auxiliary => "auxiliary",
            };
            json!([
                "typed-array",
                encoding,
                element.code,
                element.flag.map(binary_flag),
                rows(items, kv3)
            ])
        }
        Value::Flagged(flagged) => {
            let flag = match &flagged.flag {
                Flag::Binary(value) => binary_flag(*value),
                Flag::Text(name) => json!(["text", name]),
            };
            json!(["flag", flag, kv3(&flagged.value)])
        }
        Value::Object(object) => json!([
            "object",
            object
                .iter()
                .map(|(key, value)| json!([key, kv3(value)]))
                .collect::<Vec<_>>()
        ]),
        other => panic!("unhandled KV3 value {other:?}"),
    }
}

fn binary_flag(flag: BinaryFlag) -> Json {
    match flag {
        BinaryFlag::Legacy(value) => json!(["legacy", value]),
        BinaryFlag::Versioned(value) => json!(["versioned", value]),
    }
}

pub(super) fn resource_data(input: &[u8]) -> Value {
    Resource::parse(input)
        .expect("resource envelope")
        .data()
        .expect("supported DATA layout")
        .expect("decode DATA")
}

pub(super) fn voice_graph(sound: &Sound<'_>) -> Vec<u8> {
    let graph = sound.container().expect("procedural voice container");
    bytes(json!([
        kv3(&graph.control),
        rows(&graph.references, |reference| json!([
            reference.id,
            reference.name
        ])),
    ]))
}

pub(super) fn textures(textures: &[ExportedTexture]) -> Json {
    json!(rows(textures, |texture| {
        let role = match texture.role {
            Role::Colour => "colour",
            Role::Normal => "normal",
            Role::Data => "data",
            other => panic!("unhandled texture role {other:?}"),
        };
        let pack = match texture.pack {
            None => Json::Null,
            Some(Pack::Channel(channel)) => json!(["channel", channel]),
            Some(Pack::Orm) => json!("orm"),
            Some(Pack::OrmChannels(channels)) => json!(["orm-channels", channels]),
            Some(Pack::Rgb) => json!("rgb"),
            other => panic!("unhandled texture packing {other:?}"),
        };
        json!([texture.vtex, texture.uri, role, pack])
    }))
}

pub(super) fn layout(layout: &Layout) -> Json {
    json!({
        "styles": rows(&layout.styles, |include| json!(include.path)),
        "scripts": rows(&layout.scripts, |script| match script {
            Script::Include(path) => json!(["include", path]),
            Script::Inline { body } => json!(["inline", body]),
        }),
        "snippets": rows(&layout.snippets, |snippet| json!([snippet.name, panel(&snippet.panel)])),
        "root": layout.root.as_ref().map(panel),
    })
}

fn panel(panel: &Panel) -> Json {
    json!({
        "kind": panel.kind,
        "id": panel.id,
        "classes": panel.classes,
        "attributes": rows(&panel.attributes, |attr| json!([attr.name, attr.value])),
        "children": rows(&panel.children, self::panel),
    })
}

pub(super) fn style(sheet: &Stylesheet) -> Json {
    json!({
        "crc": sheet.crc32,
        "images": images(&sheet.images),
        "source_map": rows(&sheet.source_map, |loc| json!([loc.offset, loc.line, loc.column])),
        "imports": sheet.imports,
        "defines": rows(&sheet.defines, |define| json!([define.name, define.value])),
        "rules": rows(&sheet.rules, |rule| json!([
            rows(&rule.selectors, |selector| json!(rows(&selector.segments, |segment| json!([
                segment.combinator.map(|kind| match kind {
                    panorama::Combinator::Child => ">",
                    panorama::Combinator::Descendant => " ",
                }),
                compound(&segment.compound),
            ])))),
            declarations(&rule.declarations),
        ])),
        "keyframes": rows(&sheet.keyframes, |keyframes| json!([
            keyframes.name,
            rows(&keyframes.stops, |stop| json!([stop.offset, declarations(&stop.declarations)])),
        ])),
    })
}

fn compound(selector: &panorama::CompoundSelector) -> Json {
    use panorama::PseudoClass::*;
    json!([
        selector.tag,
        selector.id,
        selector.classes,
        rows(&selector.pseudos, |pseudo| match pseudo {
            Hover => json!("hover"),
            Active => json!("active"),
            Selected => json!("selected"),
            Disabled => json!("disabled"),
            Enabled => json!("enabled"),
            Focus => json!("focus"),
            DescendantFocus => json!("descendantfocus"),
            ParentDisabled => json!("parentdisabled"),
            Not(inner) => json!(["not", compound(inner)]),
            Other(name) => json!(["other", name]),
        }),
    ])
}

fn declarations(items: &[panorama::Declaration]) -> Vec<Json> {
    rows(items, |decl| json!([decl.property, decl.value]))
}

fn images(items: &[panorama::ImageRef]) -> Vec<Json> {
    rows(items, |image| {
        json!([image.path, image.width, image.height, image.crc32])
    })
}

pub(super) fn panorama_source(input: &[u8], kind: panorama::SourceKind) -> Vec<u8> {
    let resource = Resource::parse(input).expect("Panorama resource");
    let source = panorama::source_from_resource(&resource, kind, &mut Budget::default())
        .expect("Panorama source");
    bytes(json!([source.text, source.crc32, images(&source.images)]))
}

pub(super) fn vectors<const N: usize>(values: &[[f32; N]]) -> Vec<Vec<u32>> {
    values
        .iter()
        .map(|value| value.map(f32::to_bits).to_vec())
        .collect()
}

pub(super) fn snapshot(snapshot: &Snapshot) -> Json {
    match snapshot {
        Snapshot::Points { positions, normals } => {
            json!([
                "points",
                vectors(positions),
                normals.as_deref().map(vectors)
            ])
        }
        Snapshot::Streams {
            positions,
            normals,
            attributes,
            strings,
        } => json!([
            "streams",
            vectors(positions),
            normals.as_deref().map(vectors),
            rows(attributes, |stream| {
                let values = match &stream.values {
                    StreamValues::Float(values) => json!([
                        "float",
                        values.iter().copied().map(f32::to_bits).collect::<Vec<_>>()
                    ]),
                    StreamValues::Vector(values) => json!(["vector", vectors(values)]),
                    StreamValues::Int(values) => json!(["int", values]),
                    StreamValues::String(values) => json!(["string", values]),
                    StreamValues::Bone(values) => json!(["bone", values]),
                    StreamValues::Skinning(values) => json!([
                        "skinning",
                        rows(values, |point| json!([
                            point.bones,
                            point.weights.map(f32::to_bits)
                        ]))
                    ]),
                    other => panic!("unhandled snapshot stream {other:?}"),
                };
                json!([stream.name, values])
            }),
            strings,
        ]),
        other => panic!("fixture should import to a typed snapshot: {other:?}"),
    }
}

pub(super) fn particle_system(input: &[u8]) -> Vec<u8> {
    let resource = Resource::parse(input).expect("particle resource");
    let system = System::read(&resource).expect("typed particle system");
    let data = resource.data().expect("particle DATA").expect("KV3 DATA");
    bytes(json!({
        "authored": kv3(&data),
        "behavior_version": system.behavior_version,
        "counts": [
            system.max_particles as usize, system.initial_particles as usize,
            system.emitters.len(), system.initializers.len(), system.operators.len(),
            system.forces.len(), system.constraints.len(), system.renderers.len(),
        ],
        "snapshot_file": system.snapshot_file,
        "children": rows(&system.children, |child| json!([child.path, child.end_cap, child.delay.to_bits()])),
        "models": system.models().collect::<Vec<_>>(),
        "textures": system.textures().collect::<Vec<_>>(),
        "materials": system.materials().collect::<Vec<_>>(),
        "unsupported": system.unsupported_classes(),
    }))
}

pub(super) fn physics(physics: &Physics) -> Json {
    json!({
        "attributes": rows(&physics.attributes, |attr| json!([attr.group, attr.interacts_as])),
        "meshes": rows(&physics.meshes, |mesh| json!([mesh.attributes, vectors(&mesh.vertices), mesh.triangles])),
        "hulls": rows(&physics.hulls, |hull| json!([
            hull.attributes,
            vectors(&hull.vertices),
            match hull.stored {
                CornerStore::Positions => "positions",
                CornerStore::Vertices => "vertices",
                CornerStore::VertexVectors => "vertex-vectors",
                other => panic!("unhandled hull storage {other:?}"),
            },
        ])),
        "spheres": rows(&physics.spheres, |sphere| json!([sphere.attributes, sphere.center.map(f32::to_bits), sphere.radius.to_bits()])),
        "capsules": rows(&physics.capsules, |capsule| json!([capsule.attributes, vectors(&capsule.centers), capsule.radius.to_bits()])),
        "unread": physics.unread,
    })
}

pub(super) fn vpk_index(package: &Vpk) -> Vec<u8> {
    let mut out = Vec::new();
    for entry in package.entries() {
        let path = entry.path();
        out.extend_from_slice(&(path.len() as u32).to_le_bytes());
        out.extend_from_slice(path.as_bytes());
        out.extend_from_slice(&entry.crc().to_le_bytes());
        out.extend_from_slice(&entry.archive_index().to_le_bytes());
        out.extend_from_slice(&entry.archive_offset().to_le_bytes());
        out.extend_from_slice(&entry.archive_len().to_le_bytes());
        out.extend_from_slice(&(entry.preload().len() as u32).to_le_bytes());
        out.extend_from_slice(entry.preload());
    }
    out
}
