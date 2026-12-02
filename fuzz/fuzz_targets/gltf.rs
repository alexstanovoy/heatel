//! The `.glb` writer given any model, materials and clips its public types can hold, not only
//! ones a resource reads into: it refuses what glTF cannot say instead of panicking, and
//! every file it writes validates as glTF (as Bevy's loader validates it).
#![no_main]

use std::collections::HashMap;

use heatel::Model;
use heatel::anim::{Clip, ClipTracks, Keys, MorphTrack, Track};
use heatel::face::{Controller, MorphSet, Op, Target};
use heatel::gltf::{GltfOptions, write_glb};
use heatel::kv3::Value;
use heatel::material::Material;
use heatel::model::{Bone, Mesh, Primitive};
use heatel::vertices::{Attribute, InverseBind, Skin, Vertices};
use libfuzzer_sys::arbitrary::{Arbitrary, Result, Unstructured};
use libfuzzer_sys::fuzz_target;

/// A list of up to `max` items.
fn list<'a, T>(
    u: &mut Unstructured<'a>,
    max: usize,
    item: impl Fn(&mut Unstructured<'a>) -> Result<T>,
) -> Result<Vec<T>> {
    let n = u.int_in_range(0..=max)?;
    (0..n).map(|_| item(u)).collect()
}

/// A count within reach of the lists' lengths, now and then any.
fn index(u: &mut Unstructured) -> Result<usize> {
    Ok(if u.ratio(1, 16)? {
        usize::arbitrary(u)?
    } else {
        u.int_in_range(0..=8)?
    })
}

/// A list's length: now and then one other than the `n` its neighbours have.
fn length(u: &mut Unstructured, n: usize) -> Result<usize> {
    Ok(if u.ratio(1, 8)? {
        u.int_in_range(0..=n + 3)?
    } else {
        n
    })
}

fn vertices(u: &mut Unstructured) -> Result<Vertices> {
    let n = u.int_in_range(0..=48)?;
    let sized = length;
    let normals = sized(u, n)?;
    let tangents = sized(u, n)?;
    Ok(Vertices {
        positions: (0..n)
            .map(|_| <[f32; 3]>::arbitrary(u))
            .collect::<Result<_>>()?,
        normals: bool::arbitrary(u)?
            .then(|| (0..normals).map(|_| <[f32; 3]>::arbitrary(u)).collect())
            .transpose()?,
        tangents: bool::arbitrary(u)?
            .then(|| (0..tangents).map(|_| <[f32; 4]>::arbitrary(u)).collect())
            .transpose()?,
        uvs: list(u, 2, |u| {
            let len = sized(u, n)?;
            (0..len).map(|_| <[f32; 2]>::arbitrary(u)).collect()
        })?,
        extra: list(u, 2, |u| {
            let len = sized(u, n)?;
            Ok(Attribute {
                name: String::arbitrary(u)?,
                width: index(u)?,
                values: (0..len)
                    .map(|_| <[f32; 4]>::arbitrary(u))
                    .collect::<Result<_>>()?,
            })
        })?,
        skin: bool::arbitrary(u)?
            .then(|| -> Result<Skin> {
                let len = sized(u, n)?;
                Ok(Skin {
                    joints: (0..len)
                        .map(|_| <[u16; 4]>::arbitrary(u))
                        .collect::<Result<_>>()?,
                    weights: (0..len)
                        .map(|_| <[f32; 4]>::arbitrary(u))
                        .collect::<Result<_>>()?,
                })
            })
            .transpose()?,
        skin_secondary: bool::arbitrary(u)?
            .then(|| -> Result<Skin> {
                let len = sized(u, n)?;
                Ok(Skin {
                    joints: (0..len)
                        .map(|_| <[u16; 4]>::arbitrary(u))
                        .collect::<Result<_>>()?,
                    weights: (0..len)
                        .map(|_| <[f32; 4]>::arbitrary(u))
                        .collect::<Result<_>>()?,
                })
            })
            .transpose()?,
        inverse_bind_matrices: bool::arbitrary(u)?
            .then(|| -> Result<std::sync::Arc<[InverseBind]>> {
                Ok(list(u, 4, |u| {
                    Ok(InverseBind {
                        joint: u16::arbitrary(u)?,
                        matrix: <[f32; 16]>::arbitrary(u)?,
                    })
                })?
                .into())
            })
            .transpose()?,
    })
}

fn model(u: &mut Unstructured) -> Result<Model> {
    Ok(Model {
        bones: list(u, 24, |u| {
            Ok(Bone {
                name: String::arbitrary(u)?,
                parent: Option::<()>::arbitrary(u)?.map(|()| index(u)).transpose()?,
                translation: <[f32; 3]>::arbitrary(u)?,
                rotation: <[f32; 4]>::arbitrary(u)?,
                scale: f32::arbitrary(u)?,
            })
        })?,
        meshes: list(u, 3, |u| {
            Ok(Mesh {
                name: String::arbitrary(u)?,
                vertices: list(u, 2, vertices)?,
                primitives: list(u, 3, |u| {
                    Ok(Primitive {
                        vertices: index(u)?,
                        indices: list(u, 48, |u| Ok(u32::from(u8::arbitrary(u)?)))?,
                        material: String::arbitrary(u)?,
                        tint: Option::<[f32; 4]>::arbitrary(u)?,
                    })
                })?,
                morph: None,
                targets: list(u, 2, |u| {
                    Ok(Target {
                        desc: index(u)?,
                        positions: list(u, 8, |u| <[f32; 3]>::arbitrary(u))?,
                        normals: list(u, 8, |u| <[f32; 3]>::arbitrary(u))?,
                    })
                })?,
            })
        })?,
        material_groups: Vec::new(),
        attachments: Vec::new(),
    })
}

fn keys<const N: usize>(u: &mut Unstructured) -> Result<Keys<N>> {
    let n = u.int_in_range(0..=8)?;
    let values = length(u, n)?;
    Ok(Keys {
        times: (0..n).map(|_| f32::arbitrary(u)).collect::<Result<_>>()?,
        values: (0..values)
            .map(|_| <[f32; N]>::arbitrary(u))
            .collect::<Result<_>>()?,
    })
}

fn clip(u: &mut Unstructured) -> Result<Clip> {
    Ok(Clip {
        name: String::arbitrary(u)?,
        tracks: ClipTracks {
            bones: list(u, 26, |u| {
                Ok(Track {
                    rotation: keys(u)?,
                    translation: keys(u)?,
                    scale: keys(u)?,
                })
            })?,
            morphs: list(u, 4, |u| {
                Ok(MorphTrack {
                    name: String::arbitrary(u)?,
                    keys: keys(u)?,
                })
            })?,
        },
    })
}

fn material(u: &mut Unstructured, path: &str) -> Result<Material> {
    let pairs = |u: &mut Unstructured| list(u, 3, <(String, String)>::arbitrary);
    Ok(Material {
        path: path.to_owned(),
        name: String::arbitrary(u)?,
        shader: String::arbitrary(u)?,
        ints: list(u, 3, <(String, i64)>::arbitrary)?,
        floats: list(u, 3, <(String, f32)>::arbitrary)?,
        vectors: list(u, 3, <(String, [f32; 4])>::arbitrary)?,
        textures: pairs(u)?,
        extras: serde_json::Value::Null,
    })
}

fn run(u: &mut Unstructured) -> Result<()> {
    let model = model(u)?;
    let mut materials = HashMap::new();
    for mesh in &model.meshes {
        for p in &mesh.primitives {
            if bool::arbitrary(u)? {
                materials.insert(p.material.clone(), material(u, &p.material)?);
            }
        }
    }
    let clips = list(u, 2, clip)?;
    let names: Vec<&str> = model.meshes.iter().map(|m| m.name.as_str()).collect();
    let options = GltfOptions {
        name: "models/m.vmdl_c",
        meshes: bool::arbitrary(u)?.then_some(&names[..names.len().min(1)]),
        skeleton: bool::arbitrary(u)?,
        materials: &materials,
        texture_uri: &|vtex: &str| format!("{vtex}.png"),
        clips: &clips,
        generator: "fuzz",
    };
    if let Ok((glb, _)) = write_glb(&model, &options)
        && let Err(e) = gltf::Gltf::from_slice(&glb)
    {
        panic!("the writer wrote a file glTF refuses: {e}");
    }
    Ok(())
}

// Keep a drawable mesh and matching controller so arbitrary operands reach the
// animation writer even when validation rejects the unconstrained model above.
fn morph_animation(data: &[u8]) {
    let Some((&first, rest)) = data.split_first() else {
        return;
    };
    let mut morph =
        MorphSet::read(&Value::object([("m_nWidth", 3), ("m_nHeight", 1)]), "").unwrap();
    morph.flex.descs.push("shape".into());
    morph.flex.controllers.push(Controller {
        name: "face".into(),
        min: 0.0,
        max: 1.0,
    });
    let mut ops = vec![Op::Fetch1(0)];
    for &b in rest.iter().take(8) {
        ops.push(match b % 10 {
            0 => Op::Add,
            1 => Op::Sub,
            2 => Op::Mul,
            3 => Op::Div,
            4 => Op::Neg,
            5 => Op::Min,
            6 => Op::Max,
            7 => Op::Fetch1(usize::from(b >> 7)),
            8 => Op::Fetch2(0),
            _ => Op::Const(f32::from(b) - 128.0),
        });
    }
    morph.flex.rules.push((0, ops));
    let mesh = Mesh {
        name: "head".into(),
        vertices: vec![Vertices {
            positions: vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
            ..Default::default()
        }],
        primitives: vec![Primitive {
            vertices: 0,
            indices: vec![0, 1, 2],
            material: String::new(),
            tint: None,
        }],
        morph: Some(morph),
        targets: vec![Target {
            desc: 0,
            positions: vec![[0.01, 0., 0.]; 3],
            normals: vec![[0.; 3]; 3],
        }],
    };
    let model = Model {
        meshes: vec![mesh],
        bones: vec![],
        material_groups: vec![],
        attachments: vec![],
    };
    let clips = [Clip {
        name: "expression".into(),
        tracks: ClipTracks {
            bones: vec![],
            morphs: vec![MorphTrack {
                name: "face".into(),
                keys: Keys {
                    times: vec![0., 1.],
                    values: vec![[0.], [f32::from(first) / 255.]],
                },
            }],
        },
    }];
    let options = GltfOptions {
        name: "face",
        meshes: None,
        skeleton: true,
        materials: &HashMap::new(),
        texture_uri: &|s| s.to_owned(),
        generator: "fuzz",
        clips: &clips,
    };
    if let Ok((glb, _)) = write_glb(&model, &options) {
        let file = gltf::Gltf::from_slice(&glb).expect("valid morph animation");
        assert_eq!(file.animations().next().unwrap().channels().count(), 1);
    }
}

fuzz_target!(|data: &[u8]| {
    morph_animation(data);
    let _ = run(&mut Unstructured::new(data));
});
