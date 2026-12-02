use heatel::export::ExportedTexture;
use heatel::sound::{Lipsync, SoundEventGraph, SoundFormat, read_sound_events};
use heatel::texture::{Encoding, Rgba8Options, Role, VTex, VTexFormat};
use heatel::{Budget, Resource, Sound, Texture};

use crate::conformance::{png_rgba8, wav_sample_loop};
use crate::fixture::{K, kv3_file, s};
use crate::wire::{floats, resource, vtex_bytes, words};

fn bc5_texture() -> Vec<u8> {
    // Both BC4 planes are constant at 128. The indices select the first endpoint.
    let mut block = [0; 16];
    block[0] = 128;
    block[8] = 128;
    let basic = vtex_bytes(4, 4, VTexFormat::Ati2n.id(), &[], &block);
    let header = Resource::parse(&basic).expect("compiled texture");
    let edit = kv3_file(&K::Obj(vec![(
        "m_SpecialDependencies",
        K::Arr(vec![K::Obj(vec![(
            "m_String",
            s("Texture Compiler Version Image NormalizeNormals"),
        )])]),
    )]));
    let mut bytes = resource(&[
        (b"DATA", header.block(b"DATA").unwrap().to_vec()),
        (b"RED2", edit),
    ]);
    bytes.extend(block);
    bytes
}

#[test]
fn synthetic_wave1_texture_bc5_native_reconstructs_flat_normal_on_request() {
    let vtex = VTex::parse(&bc5_texture()).expect("BC5 texture");
    let pixels = vtex
        .mip(0)
        .unwrap()
        .decode_rgba8(
            0,
            0,
            Rgba8Options {
                reconstruct_normal_z: true,
                ..Rgba8Options::default()
            },
        )
        .expect("BC5 normals decode to RGB");
    assert_eq!(pixels, [128, 128, 255, 255].repeat(16));
}

#[test]
fn synthetic_wave1_texture_bc5_normal_export_reconstructs_rgb_z() {
    let texture = Texture::parse(&bc5_texture()).expect("BC5 texture");
    let normal = ExportedTexture {
        vtex: "materials/test/flat_normal.vtex".into(),
        uri: "flat_normal.png".into(),
        pack: None,
        role: Role::Normal,
    };
    let bytes = normal
        .to_png(&texture)
        .expect("PNG for a glTF normal texture");
    let (width, height, rgba) = png_rgba8(&bytes);
    assert_eq!((width, height), (4, 4));
    assert!(
        rgba.as_chunks::<4>()
            .0
            .iter()
            .all(|&pixel| pixel == [128, 128, 255, 255]),
        "a flat BC5 tangent normal must export with Z=255, first PNG pixel was {:?}",
        &rgba[..4]
    );
}

#[test]
fn synthetic_wave4_texture_native_intensity_alpha_and_alpha_only_swizzles() {
    let cases: &[(VTexFormat, &[u8], [u8; 4])] = &[
        (VTexFormat::I8, &[64], [64, 64, 64, 255]),
        (VTexFormat::Ia88, &[64, 192], [64, 64, 64, 192]),
        (VTexFormat::A8, &[64], [0, 0, 0, 64]),
    ];
    for &(format, bytes, expected) in cases {
        let bytes = vtex_bytes(1, 1, format.id(), &[], bytes);
        let texture = VTex::parse(&bytes).expect("valid intensity or alpha texture");
        let pixels = texture
            .mip(0)
            .unwrap()
            .decode_rgba8(0, 0, Rgba8Options::default())
            .expect("native intensity and alpha decoding");
        assert_eq!(pixels, expected, "{format:?} native channel mapping");
    }
}

#[test]
fn synthetic_wave4_texture_png_intensity_alpha_preserves_source_swizzle() {
    let bytes = vtex_bytes(1, 1, VTexFormat::Ia88.id(), &[], &[64, 192]);
    let texture = Texture::parse(&bytes).expect("intensity-alpha texture");
    let png = texture.to_png().expect("PNG from IA88");
    assert_eq!(
        png_rgba8(&png).2,
        [64, 64, 64, 192],
        "IA88 stores luminance in the first byte and alpha in the second"
    );
}

#[test]
fn synthetic_wave4_texture_r16f_preserves_hdr_value_in_native_linear_pixels() {
    let bytes = vtex_bytes(1, 1, VTexFormat::R16f.id(), &[], &0x4000u16.to_le_bytes());
    let texture = VTex::parse(&bytes).expect("R16F texture");
    let linear = texture
        .mip(0)
        .unwrap()
        .decode_linear_rgba32f(0, 0, Some(Encoding::Linear))
        .expect("R16F linear float decode");
    assert_eq!(linear, [[2.0, 0.0, 0.0, 1.0]]);
}

#[test]
fn synthetic_wave4_texture_rgb323232f_preserves_three_hdr_components() {
    let bytes = vtex_bytes(
        1,
        1,
        VTexFormat::Rgb323232f.id(),
        &[],
        &floats(&[0.5, 2.0, 4.0]),
    );
    let texture = VTex::parse(&bytes).expect("RGB323232F is a 12-byte native texel");
    let linear = texture
        .mip(0)
        .unwrap()
        .decode_linear_rgba32f(0, 0, Some(Encoding::Linear))
        .expect("RGB323232F linear float decode");
    assert_eq!(linear, [[0.5, 2.0, 4.0, 1.0]]);
}

#[test]
fn synthetic_wave4_texture_r32_uint_preserves_integer_texel_bits() {
    let word = 0xe102_fe7bu32.to_le_bytes();
    let bytes = vtex_bytes(1, 1, VTexFormat::R32Uint.id(), &[], &word);
    let texture = VTex::parse(&bytes).expect("R32_UINT is a four-byte native texel");
    assert_eq!(texture.mip(0).unwrap().data(), word);
}

fn ctrl_pcm(loop_start: i64, loop_end: i64) -> Vec<u8> {
    let ctrl = K::Obj(vec![
        ("_class", s("CVoiceContainerDefault")),
        (
            "m_vSound",
            K::Obj(vec![
                ("m_nFormat", s("PCM16")),
                ("m_nRate", K::Int(8000)),
                ("m_nChannels", K::Int(1)),
                ("m_nSampleCount", K::Int(8)),
                ("m_flDuration", K::Float(0.001)),
                ("m_nLoopStart", K::Int(loop_start)),
                ("m_nLoopEnd", K::Int(loop_end)),
                ("m_nStreamingSize", K::Int(16)),
            ]),
        ),
    ]);
    let mut bytes = resource(&[(b"CTRL", kv3_file(&ctrl))]);
    bytes.extend([0; 16]);
    bytes
}

#[test]
fn synthetic_wave1_sound_ctrl_pcm_wav_keeps_authored_loop_samples() {
    let bytes = ctrl_pcm(2, 6);
    let sound = Sound::parse(&bytes, &mut Budget::default()).expect("looped PCM16 CTRL sound");
    assert!(
        sound.looping(),
        "the authored nonzero start marks this sound as looping"
    );
    assert_eq!(
        wav_sample_loop(&sound.file()),
        Some((2, 6)),
        "the exported WAV smpl record must retain the exact authored first and last loop samples"
    );
}

#[test]
fn synthetic_wave1_sound_nonlooping_pcm_wav_omits_smpl_loop() {
    let bytes = ctrl_pcm(-1, 0);
    let sound = Sound::parse(&bytes, &mut Budget::default()).expect("nonlooping PCM16 CTRL sound");
    assert!(!sound.looping());
    assert_eq!(wav_sample_loop(&sound.file()), None);
}

fn binary_sound(data: Vec<u8>, stream: &[u8]) -> Vec<u8> {
    let mut bytes = resource(&[(b"DATA", data)]);
    bytes[6..8].copy_from_slice(&4u16.to_le_bytes());
    bytes.extend_from_slice(stream);
    bytes
}

#[test]
fn synthetic_wave1_sound_binary_v4_wav_keeps_authored_loop_samples() {
    // PCM16 (format tag 0), mono, 8 kHz, repeated twice by the embedded points.
    let data = words(&[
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
    let bytes = binary_sound(data, &[0; 16]);
    let sound = Sound::parse(&bytes, &mut Budget::default()).expect("looped binary v4 sound");
    assert_eq!(
        wav_sample_loop(&sound.file()),
        Some((2, 6)),
        "version-4 binary DATA contains distinct sample start and end fields"
    );
}

#[test]
fn synthetic_wave4_sound_binary_v4_adpcm_keeps_waveformat_and_frames() {
    // One 8-byte mono MS ADPCM block with four zero samples and a standard coefficient table.
    let mut format = Vec::new();
    format.extend([2u16, 1].into_iter().flat_map(u16::to_le_bytes));
    format.extend(words(&[8000, 16000]));
    format.extend([8u16, 4, 32, 4, 7].into_iter().flat_map(u16::to_le_bytes));
    format.extend(
        [
            256i16, 0, 512, -256, 0, 0, 192, 64, 240, 0, 460, -208, 392, -232,
        ]
        .into_iter()
        .flat_map(i16::to_le_bytes),
    );
    let mut data = words(&[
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
    data.extend_from_slice(&format);
    let samples = [0, 16, 0, 0, 0, 0, 0, 0];
    let bytes = binary_sound(data, &samples);
    let sound =
        Sound::parse(&bytes, &mut Budget::default()).expect("VSND v4 format tag 3 is ADPCM");
    assert_eq!(
        (sound.format(), sound.sample_rate(), sound.samples()),
        (SoundFormat::Wav, 8000, 4)
    );
    let wav = sound.file();
    assert_eq!(&wav[..4], b"RIFF");
    assert_eq!(&wav[8..16], b"WAVEfmt ");
    let fmt_length = u32::from_le_bytes(wav[16..20].try_into().unwrap()) as usize;
    assert_eq!(
        &wav[20..20 + fmt_length],
        format,
        "WAV must keep the ADPCM WAVEFORMATEX"
    );
    assert!(
        wav.windows(16)
            .any(|window| window[..8] == *b"data\x08\0\0\0" && window[8..] == samples),
        "WAV must carry the original ADPCM block in its data chunk"
    );
}

fn emphasis_sound(time_field: &'static str, value_field: &'static str) -> Vec<u8> {
    let sample = |time, value| {
        K::Obj(vec![
            (time_field, K::Float(time)),
            (value_field, K::Float(value)),
        ])
    };
    let sentence = K::Obj(vec![
        (
            "m_EmphasisSamples",
            K::Arr(vec![sample(0.125, 0.5), sample(0.25, 0.75)]),
        ),
        ("m_RunTimePhonemes", K::Arr(vec![])),
    ]);
    let ctrl = K::Obj(vec![(
        "m_vSound",
        K::Obj(vec![("m_Sentences", K::Arr(vec![sentence]))]),
    )]);
    resource(&[(b"CTRL", kv3_file(&ctrl))])
}

#[test]
fn synthetic_wave1_sound_lipsync_reads_short_emphasis_names() {
    let bytes = emphasis_sound("time", "value");
    let sync = Lipsync::parse(&bytes, &mut Budget::default()).expect("lipsync CTRL emphasis");
    assert_eq!(sync.emphasis, [(0.125, 0.5), (0.25, 0.75)]);
}

#[test]
fn synthetic_wave1_sound_lipsync_reads_m_fltime_m_flvalue() {
    let bytes = emphasis_sound("m_flTime", "m_flValue");
    let sync = Lipsync::parse(&bytes, &mut Budget::default())
        .expect("lipsync CTRL accepts m_flTime and m_flValue as emphasis field names");
    assert_eq!(sync.emphasis, [(0.125, 0.5), (0.25, 0.75)]);
}

fn ranged_soundevent() -> Vec<u8> {
    resource(&[(
        b"DATA",
        kv3_file(&K::Obj(vec![(
            "Start",
            K::Obj(vec![
                ("type", s("dota_src1_3d")),
                ("volume", s("0.8,1.0")),
                ("vsnd_files", s("sounds/test/start.vsnd")),
            ]),
        )])),
    )])
}

#[test]
fn synthetic_wave1_soundevent_graph_preserves_authored_volume_range() {
    let bytes = ranged_soundevent();
    let resource = Resource::parse(&bytes).expect("compiled sound-event resource");
    let mut graph = SoundEventGraph::default();
    graph
        .read_events(&resource, &mut Budget::default())
        .expect("ranged sound event");
    let event = graph.resolve("Start").unwrap().expect("Start event");
    assert_eq!(
        event.get("volume").and_then(heatel::kv3::Value::as_str),
        Some("0.8,1.0")
    );
}

#[test]
fn synthetic_wave1_soundevent_projection_imports_authored_volume_range() {
    let bytes = ranged_soundevent();
    let resource = Resource::parse(&bytes).expect("compiled sound-event resource");
    let events = read_sound_events(&resource, &mut Budget::default())
        .expect("typed sound events must import authored range-valued volumes");
    assert_eq!(events[0].name, "Start");
}
