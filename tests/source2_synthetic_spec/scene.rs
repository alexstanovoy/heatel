use heatel::anim::AnimationSet;
use heatel::kv3::Value;
use heatel::panorama::{Layout, read_layout, read_style};
use heatel::particle::{FloatInput, Initializer, Snapshot, System};
use heatel::physics::Physics;
use heatel::sound::token;
use heatel::world::{EntityLump, GridNav};
use heatel::{Budget, Resource, SliceSource, Vpk, read_from};

use crate::fixture::{K, kv3_file, s};
use crate::wire::{floats, resource, vpk_v1, words};

#[test]
fn synthetic_wave3_entities_murmur2_matches_engine_ascii_hash_vectors() {
    // ValveResourceFormat Tests/Utils/StringTokenTest.cs.
    assert_eq!(token("FoO"), 0x5da2_4c1a);
    assert_eq!(token("TargetName"), 0x4137_af6b);
}

#[test]
fn synthetic_wave3_entities_murmur2_preserves_non_ascii_case() {
    // String tokens lowercase only ASCII. The other UTF-8 bytes participate unchanged.
    assert_eq!(
        token("Äx"),
        0x7ff8_cde1,
        "Murmur2 of UTF-8 Äx with seed 0x31415926"
    );
    assert_eq!(token("äx"), 0x8307_5362);
}

#[test]
fn synthetic_wave3_entities_binary_v1_recovers_hashed_classname_and_targetname() {
    const CLASSNAME: u32 = 0xc61b_1c62;
    const TARGETNAME: u32 = 0x4137_af6b;
    const C_STRING: u32 = 0x1e;

    // Version 1, two hashed fields, no named attributes.
    let mut record = words(&[1, 2, 0, CLASSNAME, C_STRING]);
    record.extend_from_slice(b"info_target\0");
    record.extend(words(&[TARGETNAME, C_STRING]));
    record.extend_from_slice(b"synthetic_target\0");
    let bytes = entity_lump(K::Obj(vec![("m_keyValuesData", K::Blob(record))]));
    let resource = Resource::parse(&bytes).expect("compiled entity lump");
    let lump = EntityLump::read(&resource)
        .expect("binary entity v1 must resolve known Murmur2 key tokens");
    assert_eq!(lump.entities.len(), 1);
    assert_eq!(
        lump.entities[0].get("classname").and_then(Value::as_str),
        Some("info_target")
    );
    assert_eq!(
        lump.entities[0].get("targetname").and_then(Value::as_str),
        Some("synthetic_target")
    );
}

fn entity_lump(entity: K) -> Vec<u8> {
    resource(&[(
        b"DATA",
        kv3_file(&K::Obj(vec![
            ("m_entityKeyValues", K::Arr(vec![entity])),
            ("m_childLumps", K::Arr(vec![])),
        ])),
    )])
}

#[test]
fn synthetic_wave1_entities_outer_io_target_changes_imported_entity() {
    let read = |target| {
        let bytes = entity_lump(K::Obj(vec![
            (
                "keyValues3Data",
                K::Obj(vec![
                    ("version", K::Int(1)),
                    ("values", K::Obj(vec![("classname", s("logic_relay"))])),
                ]),
            ),
            (
                "m_connections",
                K::Arr(vec![K::Obj(vec![
                    ("m_outputName", s("OnTrigger")),
                    ("m_inputName", s("Enable")),
                    ("m_targetName", s(target)),
                    ("m_overrideParam", s("")),
                    ("m_flDelay", K::Float(0.125)),
                    ("m_nTimesToFire", K::Int(1)),
                    ("m_targetType", K::Int(7)),
                ])]),
            ),
        ]));
        let resource = Resource::parse(&bytes).expect("compiled KV3 entity lump");
        EntityLump::read(&resource)
            .expect("logic_relay with authored m_connections")
            .entities
    };
    // The current entity projection is Vec<Value>. Compare two real imports at that boundary.
    let first = read("light_a");
    let second = read("light_b");
    assert_eq!(
        first[0].get("classname").and_then(Value::as_str),
        Some("logic_relay")
    );
    assert_ne!(
        first, second,
        "changing an outer m_connections OnTrigger target must change the imported entity I/O"
    );
}

fn physics_document(shapes: Vec<(&'static str, K)>) -> K {
    let attributes = K::Obj(vec![
        ("m_CollisionGroupString", s("default")),
        ("m_InteractAsStrings", K::Arr(vec![s("solid")])),
    ]);
    K::Obj(vec![
        ("m_collisionAttributes", K::Arr(vec![attributes])),
        (
            "m_parts",
            K::Arr(vec![K::Obj(vec![("m_rnShape", K::Obj(shapes))])]),
        ),
    ])
}

fn shape_descriptor(kind: &'static str, body: K) -> K {
    K::Arr(vec![K::Obj(vec![
        ("m_nCollisionAttributeIndex", K::Int(0)),
        ("m_nSurfacePropertyIndex", K::Int(0)),
        (kind, body),
    ])])
}

fn read_physics(shapes: Vec<(&'static str, K)>) -> heatel::Result<Physics> {
    // Same collision document as the DATA of a standalone VPHYS or the PHYS of a model.
    let file = resource(&[(b"DATA", kv3_file(&physics_document(shapes)))]);
    let resource = Resource::parse(&file).expect("standalone compiled collision resource");
    let root = resource
        .data()
        .expect("collision DATA block")
        .expect("collision KV3 tree");
    Physics::from_document_root(&root, &mut Budget::default())
}

fn vector(coords: [f64; 3]) -> K {
    K::Arr(coords.into_iter().map(K::Float).collect())
}

#[test]
fn synthetic_wave3_physics_imports_sphere_instead_of_counting_it_unread() {
    let shape = shape_descriptor(
        "m_Sphere",
        K::Obj(vec![
            ("m_vCenter", vector([2.0, 4.0, 6.0])),
            ("m_flRadius", K::Float(2.0)),
        ]),
    );
    let physics = read_physics(vec![
        ("m_meshes", K::Arr(vec![])),
        ("m_hulls", K::Arr(vec![])),
        ("m_spheres", shape),
    ])
    .expect("sphere collision is a valid Rubikon aggregate shape");
    assert_eq!(
        physics.unread, 0,
        "the sphere geometry, center and radius must be imported"
    );
}

#[test]
fn synthetic_wave3_physics_imports_capsule_instead_of_counting_it_unread() {
    let shape = shape_descriptor(
        "m_Capsule",
        K::Obj(vec![
            (
                "m_vCenter",
                K::Arr(vec![vector([0.0, 0.0, 0.0]), vector([0.0, 0.0, 4.0])]),
            ),
            ("m_flRadius", K::Float(1.0)),
        ]),
    );
    let physics = read_physics(vec![
        ("m_meshes", K::Arr(vec![])),
        ("m_hulls", K::Arr(vec![])),
        ("m_capsules", shape),
    ])
    .expect("capsule collision is a valid Rubikon aggregate shape");
    assert_eq!(
        physics.unread, 0,
        "the capsule geometry, centers and radius must be imported"
    );
}

fn triangle_collision(triangles: K) -> heatel::Result<Physics> {
    let vertices = floats(&[0.0, 0.0, 0.0, 4.0, 0.0, 0.0, 0.0, 4.0, 0.0]);
    let mesh = shape_descriptor(
        "m_Mesh",
        K::Obj(vec![
            ("m_Vertices", K::Blob(vertices)),
            ("m_Triangles", triangles),
        ]),
    );
    read_physics(vec![("m_meshes", mesh), ("m_hulls", K::Arr(vec![]))])
}

#[test]
fn synthetic_wave3_physics_imports_legacy_object_triangle_indices() {
    let triangles = K::Arr(vec![K::Obj(vec![(
        "m_nIndex",
        K::Arr(vec![K::Int(0), K::Int(2), K::Int(1)]),
    )])]);
    let physics = triangle_collision(triangles)
        .expect("legacy Rubikon triangle array contains m_nIndex triples");
    assert_eq!(physics.meshes[0].triangles, [[0, 2, 1]]);
}

#[test]
fn synthetic_wave3_physics_imports_blob_triangle_indices() {
    let physics = triangle_collision(K::Blob(words(&[0, 2, 1]))).expect("binary triangle buffer");
    assert_eq!(physics.meshes[0].triangles, [[0, 2, 1]]);
}

#[test]
fn synthetic_wave3_navigation_grid_flags_are_row_major_at_negative_origin() {
    let mut bytes = words(&[
        0xFADE_BEAD,
        64.0f32.to_bits(),
        32.0f32.to_bits(),
        32.0f32.to_bits(),
        2,
        2,
        (-1i32) as u32,
        3,
    ]);
    bytes.extend([0x80, 0x01, 0x81, 0x00]);
    let grid = GridNav::read(&bytes).expect("Dota GNV grid");
    assert_eq!(
        (grid.flags(-1, 3), grid.flags(0, 3)),
        (Some(0x80), Some(0x01))
    );
    assert_eq!(
        (grid.flags(-1, 4), grid.flags(0, 4)),
        (Some(0x81), Some(0x00))
    );
    assert_eq!(grid.flags(1, 3), None);
    assert!(grid.walkable(-1, 4));
}

fn snapshot(fields: &[(&str, &[f32])]) -> heatel::Result<Snapshot> {
    let mut stream = Vec::new();
    let attributes = fields
        .iter()
        .map(|&(name, values)| {
            let bytes = floats(values);
            let field = K::Obj(vec![
                ("name", s(name)),
                (
                    "type",
                    s(if values.len() == 3 { "float3" } else { "float" }),
                ),
                ("data_offset", K::Int(stream.len() as i64)),
                ("data_size", K::Int(bytes.len() as i64)),
            ]);
            stream.extend(bytes);
            field
        })
        .collect();
    let data = kv3_file(&K::Obj(vec![
        ("num_particles", K::Int(1)),
        ("attributes", K::Arr(attributes)),
        ("string_list", K::Arr(vec![])),
    ]));
    let mut snap = words(&[0x8000_0000 | stream.len() as u32]);
    snap.extend(stream);
    let bytes = resource(&[(b"DATA", data), (b"SNAP", snap)]);
    Snapshot::read(&Resource::parse(&bytes).expect("snapshot resource"))
}

#[test]
fn synthetic_wave4_snapshot_color_float3_changes_imported_attributes() {
    let read = |color: &[f32]| {
        snapshot(&[("position", &[1.0, 2.0, 3.0]), ("color", color)])
            .expect("position and color float3 streams")
    };
    assert_ne!(
        read(&[1.0, 0.25, 0.0]),
        read(&[0.0, 0.25, 1.0]),
        "a VSnap color:float3 change must survive typed import"
    );
}

#[test]
fn synthetic_wave4_snapshot_accepts_nine_authored_attribute_streams() {
    let fields: &[(&str, &[f32])] = &[
        ("position", &[1.0, 2.0, 3.0]),
        ("normal", &[0.0, 0.0, 1.0]),
        ("color", &[1.0, 0.5, 0.125]),
        ("velocity", &[4.0, 5.0, 6.0]),
        ("radius", &[2.0]),
        ("opacity", &[0.75]),
        ("rotation", &[0.0]),
        ("rotation_speed", &[0.0]),
        ("lifespan", &[3.0]),
    ];
    let result = snapshot(fields).expect("VSnap has no eight-attribute wire limit");
    assert!(
        !matches!(result, Snapshot::Unsupported(_)),
        "all nine documented attribute streams must import, got {result:?}"
    );
}

#[test]
fn synthetic_wave4_particle_simplex_noise_is_retained_as_supported_input() {
    let initializer = K::Obj(vec![
        ("_class", s("C_INIT_InitFloat")),
        (
            "m_InputValue",
            K::Obj(vec![
                ("m_nType", s("PF_TYPE_PARTICLE_NOISE")),
                ("m_nNoiseType", s("PF_NOISE_TYPE_SIMPLEX")),
                ("m_nNoiseOctaves", K::Int(2)),
            ]),
        ),
    ]);
    let bytes = resource(&[(
        b"DATA",
        kv3_file(&K::Obj(vec![("m_Initializers", K::Arr(vec![initializer]))])),
    )]);
    let resource = Resource::parse(&bytes).expect("compiled particle");
    let system = System::read(&resource).expect("particle with simplex noise");
    let Initializer::InitFloat { value, .. } = &system.initializers[0].class else {
        panic!("expected authored C_INIT_InitFloat");
    };
    assert!(
        !matches!(value, FloatInput::Unsupported { .. }),
        "Simplex is an authored noise variant, got {value:?}"
    );
}

fn panorama_layout(children: Vec<K>) -> Layout {
    let ast = K::Obj(vec![(
        "m_AST",
        K::Obj(vec![(
            "m_pRoot",
            K::Obj(vec![
                ("eType", s("ROOT")),
                ("vecChildren", K::Arr(children)),
            ]),
        )]),
    )]);
    let bytes = resource(&[(b"LaCo", kv3_file(&ast))]);
    read_layout(&bytes).expect("compiled Panorama layout AST")
}

#[test]
fn synthetic_wave4_panorama_compiled_and_passthrough_include_kinds_remain_distinct() {
    let sheet = |kind| {
        let include = K::Obj(vec![
            ("eType", s("INCLUDE")),
            (
                "child",
                K::Obj(vec![
                    ("eType", s(kind)),
                    ("name", s("panorama/styles/test.vcss")),
                ]),
            ),
        ]);
        panorama_layout(vec![K::Obj(vec![
            ("eType", s("STYLES")),
            ("child", include),
        ])])
    };
    let compiled = sheet("REFERENCE_COMPILED");
    let passthrough = sheet("REFERENCE_PASSTHROUGH");
    assert_ne!(
        compiled.styles, passthrough.styles,
        "REFERENCE_COMPILED and REFERENCE_PASSTHROUGH select different resource resolution modes"
    );
}

#[test]
fn synthetic_wave4_panorama_inline_script_bodies_remain_distinct() {
    let layout = |script| {
        panorama_layout(vec![K::Obj(vec![
            ("eType", s("SCRIPT_BODY")),
            ("name", s(script)),
        ])])
    };
    assert_ne!(
        layout("globalThis.state = 1;"),
        layout("globalThis.state = 2;"),
        "an authored SCRIPT_BODY must survive layout import"
    );
}

#[test]
fn synthetic_wave4_panorama_stylesheet_retains_srma_line_mapping() {
    let sheet = |line| {
        let css = b"Panel { opacity: 1.0; }";
        let mut data = vec![0; 6];
        data.extend_from_slice(css);
        let entry = |offset, line| K::Arr(vec![K::Int(offset), K::Int(line), K::Int(0)]);
        let map = kv3_file(&K::Obj(vec![(
            "DBITSLC",
            K::Arr(vec![entry(0, line), entry(css.len() as i64, line + 1)]),
        )]));
        let bytes = resource(&[(b"DATA", data), (b"SrMa", map)]);
        read_style(&bytes).expect("compiled Panorama stylesheet with a source map")
    };
    assert_ne!(
        sheet(1),
        sheet(3),
        "SrMa DBITSLC source-line changes must survive stylesheet import"
    );
}

#[test]
fn synthetic_wave1_animation_one_frame_placeholder_accepts_empty_frame_block() {
    let ctrl = K::Obj(vec![(
        "embedded_animation",
        K::Obj(vec![
            ("anim_data_block", K::Int(2)),
            ("group_data_block", K::Int(3)),
        ]),
    )]);
    let clip = K::Obj(vec![
        ("m_name", s("placeholder")),
        ("fps", K::Float(30.0)),
        (
            "m_pData",
            K::Obj(vec![
                ("m_nFrames", K::Int(1)),
                (
                    "m_frameblockArray",
                    K::Arr(vec![K::Obj(vec![("m_segmentIndexArray", K::Arr(vec![]))])]),
                ),
            ]),
        ),
    ]);
    let bytes = resource(&[
        (b"CTRL", kv3_file(&ctrl)),
        (b"DATA", kv3_file(&K::Obj(vec![]))),
        (
            b"ANIM",
            kv3_file(&K::Obj(vec![("m_animArray", K::Arr(vec![clip]))])),
        ),
        (
            b"AGRP",
            kv3_file(&K::Obj(vec![(
                "m_decodeKey",
                K::Obj(vec![("m_dataChannelArray", K::Arr(vec![]))]),
            )])),
        ),
    ]);
    let resource = Resource::parse(&bytes).expect("model with placeholder animation");
    let animation = AnimationSet::read(&resource).expect("animation set");
    assert_eq!(animation.clips[0].name, "placeholder");
    let tracks = animation
        .decode_clip(0)
        .expect("empty one-frame placeholder has no pose samples to decode");
    assert!(tracks.bones.is_empty());
}

fn memory_packages() -> (SliceSource<Vec<u8>>, Vpk, Vpk) {
    let mut source = SliceSource::default();
    for (archive, member) in [("base.vpk", b"base".as_slice()), ("addon.vpk", b"overlay")] {
        let (vpk, _) = vpk_v1(&[("materials/test/tint.txt", member.to_vec())]);
        source.insert(archive, vpk);
    }
    let base = Vpk::open(&source, "base.vpk").expect("base package");
    let addon = Vpk::open(&source, "addon.vpk").expect("add-on package");
    (source, base, addon)
}

#[test]
fn synthetic_wave2_vpk_search_order_returns_first_matching_package() {
    let (source, base, addon) = memory_packages();
    let path = "materials/test/tint.txt";
    assert_eq!(
        read_from(&source, &[&addon, &base], path).expect("overlaid path"),
        b"overlay"
    );
    assert_eq!(
        read_from(&source, &[&base, &addon], path).expect("base-first path"),
        b"base"
    );
}

#[test]
fn synthetic_wave2_vpk_lookup_normalizes_backslashes() {
    let (source, base, _) = memory_packages();
    let contents = base
        .read_file(&source, r"materials\test\tint.txt")
        .expect("backslash lookup");
    assert_eq!(contents, b"base");
}

#[test]
fn synthetic_wave2_vpk_lookup_matches_ascii_case_insensitively() {
    let (source, base, _) = memory_packages();
    let contents = base
        .read_file(&source, "Materials/TEST/Tint.Txt")
        .expect("ValvePak path lookup uses case-insensitive archive keys");
    assert_eq!(contents, b"base");
}

#[test]
fn synthetic_wave3_entities_key_value_numbers_stay_typed() {
    let bytes = entity_lump(K::Obj(vec![(
        "keyValues3Data",
        K::Obj(vec![
            ("version", K::Int(1)),
            (
                "values",
                K::Obj(vec![
                    ("classname", s("info_target")),
                    ("spawnflags", K::UInt(0xf123_4567)),
                ]),
            ),
        ]),
    )]));
    let resource = Resource::parse(&bytes).expect("entity lump");
    let lump = EntityLump::read(&resource).expect("generic KV3 entity values");
    assert_eq!(
        lump.entities[0].get("spawnflags"),
        Some(&Value::UInt(0xf123_4567))
    );
}
