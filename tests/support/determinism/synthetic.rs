use std::fmt::Write;

use heatel::export::ExportedTexture;
use heatel::keyvalues;
use heatel::kv3;
use heatel::panorama::{self, SourceKind};
use heatel::particle::{BiasKind, FloatInput, Initializer, Snapshot, System};
use heatel::sound::{Sound, SoundFormat};
use heatel::texture::{Encoding, Role, Texture, VTexFormat};
use heatel::{Budget, Resource, SliceSource, Vpk};
use serde_json::json;

use crate::{Outputs, kv3_wire, projection as project, wire};

#[path = "synthetic_geometry.rs"]
mod geometry;

pub(super) const FIXTURES: &[fn() -> Outputs] = &[
    geometry::model,
    textures,
    audio,
    particles,
    panorama,
    records,
];

pub(super) fn text_kv3(body: &str) -> Vec<u8> {
    let mut out = b"<!-- kv3 -->\n".to_vec();
    out.extend_from_slice(body.as_bytes());
    out
}

fn textures() -> Outputs {
    let rgba: Vec<_> = (0u8..60).map(|index| index.wrapping_mul(37)).collect();
    let rgba = texture(5, 3, VTexFormat::Rgba8888, &rgba);
    let usage = ExportedTexture {
        vtex: "materials/pins/color.vtex".into(),
        uri: "color.ktx2".into(),
        pack: None,
        role: Role::Colour,
    };
    let uastc = usage.to_ktx2(&rgba).expect("UASTC LDR encode");
    let reader = ktx2::Reader::new(&uastc).expect("UASTC KTX2 container");
    assert!(reader.header().format.is_none());
    assert_eq!(reader.header().level_count, 4);
    let hdr = texture(
        2,
        1,
        VTexFormat::Rgb323232f,
        &wire::floats(&[0.5, 2.0, 4.0, -0.0, f32::from_bits(0x7fc0_0123), 16.0]),
    );
    let uint = texture(
        2,
        1,
        VTexFormat::R32Uint,
        &wire::words(&[0xe102_fe7b, 0x7fc0_0123]),
    );
    let ia = texture(2, 1, VTexFormat::Ia88, &[64, 192, 211, 33]);
    let mut hemi = wire::Vtex::new(
        2,
        2,
        VTexFormat::Rgba8888.id(),
        vec![vec![
            128, 128, 42, 9, 255, 255, 3, 8, 96, 203, 137, 1, 82, 21, 254, 4,
        ]],
    );
    hemi.redi = Some(b"Texture Compiler Version Mip HemiOctIsoRoughness_RG_B".to_vec());
    let normal = Texture::parse(&hemi.bytes()).expect("hemi-oct normal");
    assert_eq!(&normal.to_rgba8().unwrap()[..4], &[128, 128, 255, 42]);
    vec![
        ("uastc-ldr.ktx2", uastc),
        ("rgb323232f.ktx2", hdr.to_ktx2(Encoding::Linear)),
        ("r32-uint.ktx2", uint.to_ktx2(Encoding::Linear)),
        ("rgba.png", rgba.to_png().unwrap()),
        ("ia88.png", ia.to_png().unwrap()),
        ("hemi-oct.png", normal.to_png().unwrap()),
    ]
}

fn texture(width: u16, height: u16, format: VTexFormat, raw: &[u8]) -> Texture {
    Texture::parse(&wire::vtex_bytes(width, height, format.id(), &[], raw))
        .expect("synthetic texture")
}

fn audio() -> Outputs {
    let pcm = [0i16, 100, -500, 1050, -720, 6120, -4400, 0];
    let pcm_bytes: Vec<_> = pcm.into_iter().flat_map(i16::to_le_bytes).collect();
    let pcm_data = wire::words(&[
        8000 | 1 << 24,
        2,
        8,
        0.001f32.to_bits(),
        0,
        0,
        0,
        16,
        0,
        0,
        0,
        6,
    ]);
    let switch = voice_graph(
        r#"{
        _class = "CVoiceContainerSwitch"
        m_nMode = 1
        m_soundsToPlay = [
            { sound = resource:"sounds/pins/z.vsnd" weight = 0.25 },
            { sound = resource:"sounds/pins/a.vsnd" weight = 0.75 },
        ]
    }"#,
    );
    let mixer = voice_graph(
        r#"{
        _class = "CVoiceContainerVMixSnd"
        m_nChannels = 2
        m_graphDesc = { nodes = [{ type = "oscillator" frequency = 440.0 }, { type = "gain" amount = 0.125 }] }
    }"#,
    );
    vec![
        ("pcm16-loop.wav", binary_wav(pcm_data, &pcm_bytes)),
        ("ms-adpcm.wav", adpcm()),
        ("voice-switch.json", switch),
        ("voice-vmix.json", mixer),
    ]
}

fn adpcm() -> Vec<u8> {
    let mut format: Vec<_> = [2u16, 1].into_iter().flat_map(u16::to_le_bytes).collect();
    format.extend(wire::words(&[8000, 16000]));
    format.extend([8u16, 4, 32, 4, 7].into_iter().flat_map(u16::to_le_bytes));
    format.extend(
        [
            256i16, 0, 512, -256, 0, 0, 192, 64, 240, 0, 460, -208, 392, -232,
        ]
        .into_iter()
        .flat_map(i16::to_le_bytes),
    );
    let mut data = wire::words(&[
        8000 | 3 << 16 | 1 << 24,
        u32::MAX,
        4,
        0.0005f32.to_bits(),
        0,
        28,
        format.len() as u32,
        8,
        0,
        0,
        0,
        0,
    ]);
    data.extend(format);
    binary_wav(data, &[0, 16, 0, 16, 0, 12, 0, 0x21])
}

fn binary_wav(data: Vec<u8>, samples: &[u8]) -> Vec<u8> {
    let mut wire = wire::resource(&[(b"DATA", data)]);
    wire[6..8].copy_from_slice(&4u16.to_le_bytes());
    wire.extend_from_slice(samples);
    let sound = Sound::parse(&wire, &mut Budget::default()).expect("synthetic VSND");
    assert_eq!(sound.format(), SoundFormat::Wav);
    sound.file().into_owned()
}

fn voice_graph(control: &str) -> Vec<u8> {
    let names = ["sounds/pins/z.vsnd", "sounds/pins/a.vsnd"];
    let mut refs = wire::words(&[8, names.len() as u32]);
    let mut name_at = 8 + 16 * names.len();
    for (id, name) in [47u64, 12].into_iter().zip(names) {
        refs.extend(id.to_le_bytes());
        refs.extend(wire::words(&[(name_at - refs.len()) as u32, 0]));
        name_at += name.len() + 1;
    }
    for name in names {
        refs.extend(name.as_bytes());
        refs.push(0);
    }
    let wire = wire::resource(&[(b"CTRL", text_kv3(control)), (b"RERL", refs)]);
    let sound = Sound::parse(&wire, &mut Budget::default()).expect("procedural VSND");
    project::voice_graph(&sound)
}

fn particles() -> Outputs {
    let system = wire::resource(&[(
        b"DATA",
        text_kv3(
            r#"{
        m_nBehaviorVersion = 5
        m_Initializers = [
            { _class = "C_INIT_RandomLifeTime" m_fLifetimeMin = 0.25 m_fLifetimeMax = 2.75 m_fLifetimeRandExponent = 3.0 },
            { _class = "C_INIT_RandomRadius" m_flRadiusMin = 4.0 m_flRadiusMax = 10.0 m_flRadiusRandExponent = 0.5 },
            { _class = "C_INIT_InitFloat" m_nFieldOutput = 7 m_InputValue = {
                m_nType = "PF_TYPE_PARTICLE_NOISE" m_nNoiseType = "PF_NOISE_TYPE_SIMPLEX" m_nNoiseOctaves = 3
            } }
        ]
    }"#,
        ),
    )]);
    let system =
        System::read(&Resource::parse(&system).unwrap()).expect("legacy particle initializers");
    let initializers = project::rows(&system.initializers, |initializer| {
        let Initializer::InitFloat {
            field,
            value,
            strength,
            ..
        } = &initializer.class
        else {
            panic!("fixture initializer should import into InitFloat");
        };
        let FloatInput::Literal(strength) = strength else {
            panic!("fixture strength should be constant");
        };
        let value = match value {
            FloatInput::Random {
                min,
                max,
                bias,
                varying,
                sign_flip,
            } => json!([
                "random",
                min.to_bits(),
                max.to_bits(),
                bias.map(|b| (b.kind == BiasKind::Exponential, b.parameter.to_bits())),
                varying,
                sign_flip
            ]),
            FloatInput::SimplexNoise(noise) => json!([
                "simplex",
                noise.field.id(),
                noise.output.map(f32::to_bits),
                noise.scale.to_bits(),
                noise.offset.to_bits(),
                noise.offset_rate.map(f32::to_bits),
                noise.octaves
            ]),
            other => panic!("unexpected initializer input {other:?}"),
        };
        json!([field.id(), value, strength.to_bits()])
    });
    vec![
        (
            "particle-initializers.json",
            project::bytes(json!([system.behavior_version, initializers])),
        ),
        (
            "particle-snapshot.json",
            project::bytes(project::snapshot(&snapshot())),
        ),
    ]
}

fn snapshot() -> Snapshot {
    let fields: &[(&str, &[f32])] = &[
        ("position", &[1.0, 2.0, 3.0]),
        ("normal", &[0.0, 0.0, 1.0]),
        ("color", &[1.0, 0.5, 0.125]),
        ("velocity", &[4.0, 5.0, 6.0]),
        ("radius", &[2.0]),
        ("opacity", &[0.75]),
        ("rotation", &[-0.0]),
        ("rotation_speed", &[0.5]),
        ("lifespan", &[3.0]),
    ];
    let mut data = String::from("{ num_particles = 2 string_list = [] attributes = [");
    let mut payload = Vec::new();
    for (name, values) in fields {
        let kind = if values.len() == 3 { "float3" } else { "float" };
        write!(
            data,
            r#"{{ name = "{name}" type = "{kind}" data_offset = {} data_size = {} }},"#,
            payload.len(),
            8 * values.len()
        )
        .unwrap();
        payload.extend(wire::floats(values));
        payload.extend(values.iter().flat_map(|value| (value + 0.25).to_le_bytes()));
    }
    data.push_str("] }");
    let mut snap = wire::words(&[0x8000_0000 | payload.len() as u32]);
    snap.extend(payload);
    let wire = wire::resource(&[(b"DATA", text_kv3(&data)), (b"SNAP", snap)]);
    let snapshot = Snapshot::read(&Resource::parse(&wire).unwrap()).expect("nine-stream SNAP");
    assert!(matches!(&snapshot, Snapshot::Streams { attributes, .. } if attributes.len() >= 7));
    snapshot
}

fn panorama() -> Outputs {
    let xml = envelope(br#"<root><styles><include src="s2r://panorama/styles/pin.vcss"/></styles><Panel id="root" class="wide solid"><Label text="A &amp; B" hittest="false"/></Panel></root>"#);
    let compiled = wire::resource(&[(
        b"LaCo",
        text_kv3(
            r#"{
        m_AST = { m_pRoot = { eType = "ROOT" vecChildren = [
            { eType = "STYLES" child = { eType = "INCLUDE" child = { eType = "REFERENCE_COMPILED" name = "panorama/styles/pin.vcss" } } },
            { eType = "SCRIPT_BODY" name = "globalThis.pin = 1;" },
            { eType = "PANEL" name = "Panel" vecChildren = [
                { eType = "PANEL_ATTRIBUTE" name = "id" child = { name = "main" } },
                { eType = "PANEL" name = "Label" child = { eType = "PANEL_ATTRIBUTE" name = "text" child = { name = "Pinned" } } },
            ] },
        ] } }
    }"#,
        ),
    )]);
    let css = b"@define color: #fff; Panel:hover > .wide { opacity: 0.5; color: color; }";
    let map = text_kv3(&format!(
        "{{ DBITSLC = [[0, 1, 2], [{}, 5, 3]] }}",
        css.len()
    ));
    let stylesheet = wire::resource(&[(b"DATA", source_payload(css)), (b"SrMa", map)]);
    let sheet = panorama::read_style(&stylesheet).expect("stylesheet with SrMa");
    assert_eq!(sheet.source_map.len(), 2);
    let js = envelope(b"const pin = 42;\n");
    let svg = envelope(br#"<svg xmlns="http://www.w3.org/2000/svg"><path d="M0 0L1 1"/></svg>"#);
    vec![
        ("panorama-xml.json", layout(&xml)),
        ("panorama-compiled-layout.json", layout(&compiled)),
        (
            "panorama-style-srma.json",
            project::bytes(project::style(&sheet)),
        ),
        (
            "panorama-js.json",
            project::panorama_source(&js, SourceKind::JavaScript),
        ),
        (
            "panorama-svg.json",
            project::panorama_source(&svg, SourceKind::Svg),
        ),
    ]
}

fn source_payload(text: &[u8]) -> Vec<u8> {
    let mut data = wire::words(&[crc32fast::hash(text)]);
    data.extend_from_slice(&0u16.to_le_bytes());
    data.extend_from_slice(text);
    data
}

fn envelope(text: &[u8]) -> Vec<u8> {
    wire::resource(&[(b"DATA", source_payload(text))])
}

fn layout(compiled: &[u8]) -> Vec<u8> {
    let layout = panorama::read_layout(compiled).expect("Panorama layout");
    project::bytes(project::layout(&layout))
}

fn records() -> Outputs {
    let kv1 = keyvalues::parse_ordered(
        r#"
        #base "base.txt"
        "Root" { "z" "desktop" [$WIN32] "a" [$LINUX] "unix" "z" "mobile" [!$WIN32] }
    "#,
    )
    .expect("ordered KV1");
    let mut source = SliceSource::default();
    let files = [
        ("sample/z.txt", b"last alphabetically".to_vec()),
        ("sample/a.txt", b"first alphabetically".to_vec()),
        ("sample/m.txt", b"middle".to_vec()),
    ];
    source.insert("sample.vpk", wire::vpk_v1(&files).0);
    let package = Vpk::open(&source, "sample.vpk").expect("VPK index");
    assert_eq!(
        package.read_file(&source, r"\SAMPLE\A.TXT").unwrap(),
        files[1].1
    );
    let (flagged, typed) = binary_kv3();
    vec![
        ("bvcd-lzma.json", choreography()),
        (
            "kv1-ordered.json",
            project::bytes(project::ordered_kv1(&kv1)),
        ),
        (
            "kv3-binary-types.json",
            project::bytes(json!([
                [flagged.format, project::kv3(&flagged.root)],
                [typed.format, project::kv3(&typed.root)],
            ])),
        ),
        ("vpk-index.bin", project::vpk_index(&package)),
    ]
}

fn binary_kv3() -> (kv3::Document, kv3::Document) {
    use kv3_wire::{K, kv3_file, s};
    let path = "materials/pins/color.vtex";
    let mut flagged = kv3_file(&s(path));
    let type_at = 40 + path.len() + 1;
    flagged[type_at] |= 0x80;
    flagged.insert(type_at + 1, 1); // Legacy RESOURCE flag.
    let empty_strings = kv3_file(&K::Bool(false));
    let mut typed = empty_strings[..40].to_vec();
    typed.push(10); // ARRAY_TYPED.
    typed.extend(wire::words(&[3]));
    typed.push(3); // INT64.
    typed.extend([-4i64, 19, 193].into_iter().flat_map(i64::to_le_bytes));
    typed.extend(wire::words(&[u32::MAX]));
    (
        kv3::decode(&flagged).expect("flagged KV3 value"),
        kv3::decode(&typed).expect("shared KV3 array element type"),
    )
}

fn choreography() -> Vec<u8> {
    // Valve LZMA1 envelope for a BVCD v17 scene with one actor, one channel, and two flex samples.
    let compressed = b"LZMA\x6b\0\0\0\x36\0\0\0\x5d\0\0\x80\0\
        \0\x31\x1d\x88\x89\xc7\x3a\x09\xec\x3f\x83\xc6\x17\x5b\x42\xf5\
        \xc4\x03\x8b\x3f\xdb\xd9\x54\xcc\xed\xf4\x83\x03\x2e\x11\xfd\x9c\
        \xe7\x73\x0f\x12\x38\x25\x28\xd3\x10\xe4\x53\x68\xcc\x35\xc2\xab\
        \x9f\xff\xa6\x21\x80\0";
    let strings = b"actor\0face\0expression\0\0smile\0";
    let name = b"scenes/pins/smile.vcd\0";
    let payload_at = 48 + 20 + strings.len() + name.len();
    let mut data = wire::words(&[
        24,
        1,
        40,
        5,
        52,
        strings.len() as u32,
        (68 + strings.len() - 24) as u32,
        (payload_at - 28) as u32,
        compressed.len() as u32,
        1000,
        0,
        0,
        0,
        6,
        11,
        22,
        23,
    ]);
    data.extend_from_slice(strings);
    data.extend_from_slice(name);
    data.extend_from_slice(compressed);
    let edit = text_kv3(
        r#"{ m_SpecialDependencies = [{ m_CompilerIdentifier = "CompileChoreoSceneFileData" }] }"#,
    );
    let wire = wire::resource(&[(b"DATA", data), (b"RED2", edit)]);
    let mut wire = wire;
    wire[6..8].copy_from_slice(&1u16.to_le_bytes());
    let decoded = project::resource_data(&wire);
    assert_eq!(
        decoded.get("scenes").unwrap().slice()[0]
            .get("name")
            .and_then(kv3::Value::as_str),
        Some("scenes/pins/smile.vcd")
    );
    project::bytes(project::kv3(&decoded))
}
