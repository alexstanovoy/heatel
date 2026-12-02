use super::{
    EmbeddedImage, Encoding, Rgba8Options, Texture, TextureMeta, VTex, VTexFormat, embedded_image,
};

#[test]
fn float_texture_transfer_keeps_the_authored_nan_bits() {
    let bits = 0xff80_0123u32;
    let input = fixture([1, 1, 1], VTexFormat::R32f, 0, &[&bits.to_le_bytes()], &[]);
    let texture = VTex::parse(&input).unwrap();
    let mip = texture.mip(0).unwrap();
    let pixels = mip
        .decode_linear_rgba32f(0, 0, Some(Encoding::Srgb))
        .unwrap();
    assert_eq!(pixels[0][0].to_bits(), bits);
}

fn fixture(
    [width, height, depth]: [u16; 3],
    format: VTexFormat,
    flags: u16,
    mips: &[&[u8]],
    sheet: &[u8],
) -> Vec<u8> {
    let mut data = vec![0; 40];
    data[..2].copy_from_slice(&1u16.to_le_bytes());
    data[2..4].copy_from_slice(&flags.to_le_bytes());
    for (target, side) in data[20..26]
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .zip([width, height, depth])
    {
        *target = side.to_le_bytes();
    }
    data[26] = format.id();
    data[27] = mips.len() as u8;
    if !sheet.is_empty() {
        data[32..36].copy_from_slice(&8u32.to_le_bytes());
        data[36..40].copy_from_slice(&1u32.to_le_bytes());
        for value in [2, 8, sheet.len() as u32] {
            data.extend(value.to_le_bytes());
        }
        data.extend(sheet);
    }

    let mut file = vec![0; 28];
    let resource_size = (file.len() + data.len()) as u32;
    file[..4].copy_from_slice(&resource_size.to_le_bytes());
    file[4..6].copy_from_slice(&12u16.to_le_bytes());
    file[8..12].copy_from_slice(&8u32.to_le_bytes());
    file[12..16].copy_from_slice(&1u32.to_le_bytes());
    file[16..20].copy_from_slice(b"DATA");
    file[20..24].copy_from_slice(&8u32.to_le_bytes());
    file[24..28].copy_from_slice(&(data.len() as u32).to_le_bytes());
    file.extend(data);
    for mip in mips.iter().rev() {
        file.extend_from_slice(mip);
    }
    file
}

#[test]
fn volume_depth_halves_in_authored_mip_order() {
    let top: Vec<_> = [1; 32].into_iter().chain([2; 32]).collect();
    let file = fixture(
        [4, 2, 2],
        VTexFormat::Rgba8888,
        0x220,
        &[&top, &[3; 8], &[4; 4]],
        &[],
    );
    let texture = VTex::parse(&file).unwrap();
    assert!(texture.meta().flags.is_volume());
    assert_eq!(texture.meta().mip_count, 3);
    assert_eq!(texture.meta().encoding_hint(), Some(Encoding::Linear));
    let mip = texture.mip(0).unwrap();
    assert_eq!(mip.dimensions(), [4, 2, 2]);
    assert_eq!(mip.image(1, 0), Some([2; 32].as_slice()));
    let mip = texture.mip(1).unwrap();
    assert_eq!(mip.dimensions(), [2, 1, 1]);
    assert_eq!(mip.data(), &[3; 8]);
    assert!(mip.image(1, 0).is_none());
    assert_eq!(texture.mip(2).unwrap().data(), &[4; 4]);
    assert!(texture.mip(3).is_none());
}

#[test]
fn rgba16f_cube_preserves_face_order_and_expands_hdr_values() {
    let backing: Vec<_> = (0..6u16)
        .flat_map(|face| [0x4000 + face, 0xC400, 1, 0x3800])
        .flat_map(u16::to_le_bytes)
        .collect();
    let file = fixture([1, 1, 1], VTexFormat::Rgba16161616f, 0x10, &[&backing], &[]);
    let texture = VTex::parse(&file).unwrap();
    assert!(texture.meta().flags.is_cube());
    let mip = texture.mip(0).unwrap();
    assert_eq!(mip.image(0, 4), backing.get(32..40));
    assert!(mip.image(0, 6).is_none());
    assert_eq!(
        mip.decode_linear_rgba32f(0, 0, None).unwrap(),
        [[2.0, -4.0, 2.0f32.powi(-24), 0.5]]
    );
    assert_eq!(
        mip.decode_rgba8(0, 0, Rgba8Options::default()).unwrap(),
        [255, 0, 0, 128]
    );
}

#[test]
fn bc6h_full_precision_mode_decodes_reversed_endpoint_bits() {
    let block = [
        79, 54, 41, 158, 30, 206, 89, 170, 3, 16, 136, 215, 16, 177, 46, 191,
    ];
    let decoded = super::bc6::block(&block);
    assert_eq!(decoded[0], [0x1BF2, 0x1957, 0x54EA]);
    assert_eq!(decoded[15], [0x1BF3, 0x1957, 0x54EB]);
    let file = fixture([4, 4, 1], VTexFormat::Bc6h, 0, &[&block], &[]);
    let texture = VTex::parse(&file).unwrap();
    let mip = texture.mip(0).unwrap();
    let linear = mip.decode_linear_rgba32f(0, 0, None).unwrap();
    assert_eq!(linear[0][2], 78.625);
    assert_eq!(
        mip.decode_rgba8(0, 0, Rgba8Options::default()).unwrap()[2],
        255
    );
}

#[test]
fn bc5_preserves_xy_and_can_reconstruct_positive_z() {
    let block = [128, 0, 0, 0, 0, 0, 0, 0, 128, 0, 0, 0, 0, 0, 0, 0];
    let file = fixture([2, 3, 1], VTexFormat::Ati2n, 0, &[&block], &[]);
    let texture = VTex::parse(&file).unwrap();
    let mip = texture.mip(0).unwrap();
    assert_eq!(
        mip.decode_rgba8(0, 0, Rgba8Options::default()).unwrap(),
        [128, 128, 0, 255].repeat(6)
    );
    let options = Rgba8Options {
        reconstruct_normal_z: true,
        ..Rgba8Options::default()
    };
    assert_eq!(
        mip.decode_rgba8(0, 0, options).unwrap(),
        [128, 128, 255, 255].repeat(6)
    );
}

#[test]
fn bc1_transparency_and_bc3_four_color_interpolation_use_distinct_palettes() {
    let color = [0, 0, 0, 0xF8, 0xFF, 0xFF, 0xFF, 0xFF];
    let bc1 = VTex::parse(&fixture([1, 1, 1], VTexFormat::Dxt1, 0, &[&color], &[])).unwrap();
    let options = Rgba8Options::default();
    assert_eq!(
        bc1.mip(0).unwrap().decode_rgba8(0, 0, options).unwrap(),
        [0; 4]
    );
    let bc3 = [128, 0, 0, 0, 0, 0, 0, 0]
        .into_iter()
        .chain(color)
        .collect::<Vec<_>>();
    let bc3 = VTex::parse(&fixture([1, 1, 1], VTexFormat::Dxt5, 0, &[&bc3], &[])).unwrap();
    assert_eq!(
        bc3.mip(0).unwrap().decode_rgba8(0, 0, options).unwrap(),
        [170, 0, 0, 128]
    );
}

#[test]
fn rgba8_converts_rgb_transfer_and_preserves_alpha() {
    let file = fixture(
        [1, 1, 1],
        VTexFormat::Rgba8888,
        0,
        &[&[128, 128, 128, 128]],
        &[],
    );
    let texture = VTex::parse(&file).unwrap();
    let mip = texture.mip(0).unwrap();
    let options = Rgba8Options {
        output_encoding: Some(Encoding::Linear),
        ..Rgba8Options::default()
    };
    assert_eq!(
        mip.decode_rgba8(0, 0, options).unwrap_err().to_string(),
        "vtex: texture source encoding is unspecified"
    );
    let options = Rgba8Options {
        source_encoding: Some(Encoding::Srgb),
        ..options
    };
    assert_eq!(mip.decode_rgba8(0, 0, options).unwrap(), [55, 55, 55, 128]);
}

#[test]
fn sprite_sheet_keeps_all_image_rectangles_in_frame_order() {
    let mut sheet: Vec<_> = [
        8u32,
        1,
        17,
        1,
        24,
        1,
        2.0f32.to_bits(),
        0,
        0,
        0,
        1.0f32.to_bits(),
        8,
        2,
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect();
    let images = [[0.0f32, 0.25, 0.5, 1.0], [0.5, 0.0, 1.0, 1.0]];
    for rect in images {
        sheet.extend(
            rect.into_iter()
                .chain([0.0, 0.0, 1.0, 1.0])
                .flat_map(f32::to_le_bytes),
        );
    }
    let file = fixture([4, 4, 1], VTexFormat::Rgba8888, 0, &[&[0; 64]], &sheet);
    let metadata = TextureMeta::read(&file).unwrap();
    let sheet = metadata.sheet.unwrap();
    let sequence = &sheet.sequences[0];
    assert_eq!(sequence.id, 17);
    assert!(sequence.clamp);
    assert_eq!(sequence.total_time, 2.0);
    for (frame, expected) in sequence.frames[0].images.iter().zip(images) {
        assert_eq!(frame.cropped, expected);
    }
    assert_eq!(sequence.frames[0].images.len(), 2);
    assert_eq!(
        Texture::parse(&file).unwrap().first_frame_rect(),
        Some([0, 1, 2, 4])
    );
}

#[test]
fn eac_keeps_high_index_bits_and_eleven_bit_precision() {
    // Table 13, multiplier 2 and selector 3 at the first texel only.
    let channel = [103, 0x2D, 3 << 5, 0, 0, 0, 0, 0];
    let file = fixture([4, 4, 1], VTexFormat::R11Eac, 0, &[&channel], &[]);
    let texture = VTex::parse(&file).unwrap();
    let mip = texture.mip(0).unwrap();
    let linear = mip.decode_linear_rgba32f(0, 0, None).unwrap();
    assert_eq!(linear[0], [668.0 / 2047.0, 0.0, 0.0, 1.0]);
    assert_eq!(linear[15], [812.0 / 2047.0, 0.0, 0.0, 1.0]);
}

#[test]
fn jpeg_wrapper_preserves_the_encoded_stream() {
    let jpeg = [0xFF, 0xD8, 0xFF, 0xD9];
    let file = fixture([1, 1, 1], VTexFormat::JpegDxt5, 0, &[&jpeg], &[]);
    assert_eq!(
        TextureMeta::read(&file).unwrap().format,
        VTexFormat::JpegDxt5
    );
    assert_eq!(
        embedded_image(&file).unwrap(),
        Some(EmbeddedImage::Jpeg(&jpeg))
    );
    assert_eq!(
        VTex::parse(&file).unwrap_err().to_string(),
        "vtex: unsupported format id 17"
    );
}

#[test]
fn png_16_bit_samples_keep_precision_in_the_native_texture() {
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, 2, 1);
    encoder.set_color(png::ColorType::GrayscaleAlpha);
    encoder.set_depth(png::BitDepth::Sixteen);
    let mut writer = encoder.write_header().unwrap();
    writer
        .write_image_data(&[0x12, 0x34, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF])
        .unwrap();
    writer.finish().unwrap();

    let file = fixture([2, 1, 1], VTexFormat::PngRgba8888, 0, &[&png], &[]);
    let native = VTex::parse(&file).unwrap();
    assert_eq!(native.pixel_format(), super::PixelFormat::Rgba16);
    assert_eq!(
        native.mip(0).unwrap().data(),
        &[
            0x34, 0x12, 0x34, 0x12, 0x34, 0x12, 0x67, 0x45, 0xAB, 0x89, 0xAB, 0x89, 0xAB, 0x89,
            0xEF, 0xCD,
        ]
    );
    assert_eq!(
        Texture::parse(&file).unwrap().mips()[0],
        [0x12, 0x12, 0x12, 0x45, 0x89, 0x89, 0x89, 0xCD]
    );
}

#[test]
fn array_layers_are_constant_across_mips() {
    let file = fixture(
        [2, 2, 2],
        VTexFormat::Rgba8888,
        0x40,
        &[&[0; 32], &[1, 2, 3, 4, 5, 6, 7, 8]],
        &[],
    );
    let array = VTex::parse(&file).unwrap();
    assert!(array.meta().flags.is_array());
    let mip = array.mip(1).unwrap();
    assert_eq!(mip.dimensions(), [1, 1, 2]);
    assert_eq!(mip.image(1, 0), Some([5, 6, 7, 8].as_slice()));
}

#[test]
fn block_volume_mips_skip_padded_depth_slices() {
    let mut mip_one = [0xEE; 32];
    mip_one[..8].fill(2);
    mip_one[8..16].fill(3);
    let data = fixture(
        [4, 4, 4],
        VTexFormat::Dxt1,
        0x20,
        &[&[1; 32], &mip_one, &[4; 8]],
        &[],
    );
    let texture = VTex::parse(&data).unwrap();
    assert_eq!(texture.mip(0).unwrap().data(), &[1; 32]);
    let mip = texture.mip(1).unwrap();
    assert_eq!(mip.dimensions(), [2, 2, 2]);
    assert_eq!(mip.data().len(), 16);
    assert_eq!(mip.image(1, 0), Some([3; 8].as_slice()));
    assert_eq!(texture.mip(2).unwrap().data(), &[4; 8]);
}

#[path = "../../tests/support/wire_builders.rs"]
mod wire;

#[test]
fn legacy_formats_shift_flags_and_preserve_mip_order() {
    use super::PixelFormat::*;
    for (id, format) in [(0, Rgba8), (5, R8), (13, Bc1), (15, Bc3), (79, Rg16)] {
        // With width one the first word looks like a modern version. These reflectivity
        // bits even form valid 2 x 1 RGBA8 dimensions at the modern header offsets.
        let mut header = [0; 40];
        header[..8].copy_from_slice(&[1, 0, 8, 0, 1, 0, id, 2]);
        header[14..16].copy_from_slice(&(0x10u16 << 4).to_le_bytes());
        header[20..28].copy_from_slice(&[2, 0, 1, 0, 1, 0, 4, 1]);
        let mut file = wire::resource(&[(b"DATA", header.to_vec())]);
        let small = vec![3; 6 * format.level_size(1, 4).unwrap()];
        let large = vec![7; 6 * format.level_size(1, 8).unwrap()];
        file.extend(&small);
        file.extend(&large);
        let texture = VTex::parse(&file).unwrap();
        assert!(texture.meta().flags.is_cube());
        assert_eq!(texture.pixel_format(), format);
        assert_eq!(texture.mip(1).unwrap().data(), small);
        assert_eq!(texture.mip(0).unwrap().data(), large);
        assert!(VTex::parse(&file[..file.len() - 1]).is_err());
    }
}

#[test]
fn malformed_legacy_headers_and_oversized_mips_are_rejected() {
    let mut header = [0; 32];
    header[..8].copy_from_slice(&[4, 0, 4, 0, 1, 0, 13, 1]);
    for cut in 0..32 {
        assert!(TextureMeta::read(&wire::resource(&[(b"DATA", header[..cut].to_vec())])).is_err());
    }
    for (at, byte) in [(0, 0), (1, 255), (6, 255), (7, 25)] {
        let mut bad = header;
        bad[at] = byte;
        assert!(TextureMeta::read(&wire::resource(&[(b"DATA", bad.to_vec())])).is_err());
    }
    let mut file = wire::resource(&[(b"DATA", header.to_vec())]);
    file.extend([0; 8]);
    let res = crate::Resource::parse(&file).unwrap();
    assert!(VTex::from_resource_in(&res, &mut crate::Budget::new(7)).is_err());
}

#[test]
fn hdr_rgb_and_integer_ids_keep_their_ktx_layouts() {
    for (format, bytes, vk) in [
        (
            VTexFormat::Rgb323232f,
            wire::floats(&[1.5, -2.0, 0.25]),
            ktx2::Format::R32G32B32_SFLOAT,
        ),
        (
            VTexFormat::R32Uint,
            93u32.to_le_bytes().to_vec(),
            ktx2::Format::R32_UINT,
        ),
    ] {
        let file = fixture([1; 3], format, 0, &[&bytes], &[]);
        let ktx = Texture::parse(&file).unwrap().to_ktx2(Encoding::Linear);
        let reader = ktx2::Reader::new(&ktx).unwrap();
        assert_eq!(reader.header().format, Some(vk));
        assert_eq!(reader.header().type_size, 4);
        assert_eq!(reader.levels().next().unwrap().data, bytes);
        let native = VTex::parse(&file).unwrap();
        let mip = native.mip(0).unwrap();
        let linear = mip.decode_linear_rgba32f(0, 0, None).unwrap();
        if format == VTexFormat::R32Uint {
            assert_eq!(linear, [[93.0, 0.0, 0.0, 1.0]]);
            assert_eq!(
                mip.decode_rgba8(0, 0, Default::default()).unwrap(),
                [93, 0, 0, 255]
            );
        } else {
            assert_eq!(linear, [[1.5, -2.0, 0.25, 1.0]]);
        }
        assert!(VTex::parse(&file[..file.len() - 1]).is_err());
    }
}

#[test]
fn hemi_oct_normals_use_the_compiled_channels_and_budget() {
    let mut tex = wire::Vtex::new(
        2,
        1,
        VTexFormat::Rgba8888.id(),
        vec![vec![128, 128, 42, 9, 255, 255, 3, 8]],
    );
    tex.redi = Some(b"Texture Compiler Version Mip HemiOctIsoRoughness_RG_B".to_vec());
    let file = tex.bytes();
    let normal = Texture::parse(&file).unwrap().to_rgba8().unwrap();
    assert_eq!(normal[..4], [128, 128, 255, 42]);
    assert_eq!(normal[4..], [255, 128, 128, 3]);
    let native = VTex::parse(&file).unwrap();
    let mip = native.mip(0).unwrap();
    assert_eq!(&mip.data()[..4], &[128, 128, 42, 9]);
    assert_eq!(mip.decode_rgba8(0, 0, Default::default()).unwrap(), normal);
    assert!(Texture::parse(&file[..file.len() - 1]).is_err());
    assert!(Texture::parse_in(&file, &mut crate::Budget::new(8)).is_err());

    tex.redi = Some(b"Texture Compiler Version Mip HemiOctNormal".to_vec());
    assert_eq!(
        &Texture::parse(&tex.bytes()).unwrap().to_rgba8().unwrap()[..4],
        [128, 128, 255, 9]
    );
    tex.redi
        .as_mut()
        .unwrap()
        .extend(b"\0Texture Compiler Version Mip AnisoRoughness_RG");
    assert_eq!(
        &Texture::parse(&tex.bytes()).unwrap().to_rgba8().unwrap()[..4],
        [128, 128, 42, 9]
    );
}

#[test]
fn legacy_edit_info_applies_only_the_texture_compilers_special_dependencies() {
    let normal = b"Texture Compiler Version Mip HemiOctIsoRoughness_RG_B";
    let mut redi = vec![0; 80];
    redi[24..32].copy_from_slice(&[56, 0, 0, 0, 1, 0, 0, 0]);
    redi.extend(wire::words(&[16, 13 + normal.len() as u32, 0, 0]));
    redi.extend(normal);
    redi.extend(b"\0CompileTexture\0");
    // Unreferenced bytes in REDI are not authored processors.
    redi.extend(b"Texture Compiler Version Mip AnisoRoughness_RG\0");
    let raw = [128, 128, 16, 1];
    let base = wire::vtex_bytes(1, 1, 4, &[], &raw);
    let base = crate::Resource::parse(&base).unwrap();
    let decode = |edit: &[u8]| {
        let mut file = wire::resource(&[
            (b"DATA", base.block(b"DATA").unwrap().to_vec()),
            (b"REDI", edit.to_vec()),
        ]);
        file.extend(raw);
        Texture::parse(&file)?.to_rgba8()
    };
    assert_eq!(decode(&redi).unwrap(), [128, 128, 255, 16]);
    redi[96 + normal.len() + 1] = b'X';
    assert_eq!(decode(&redi).unwrap(), raw);
    for (at, word) in [(24, u32::MAX), (28, u32::MAX), (80, 0x8000_0000)] {
        let mut bad = redi.clone();
        bad[at..at + 4].copy_from_slice(&word.to_le_bytes());
        assert!(decode(&bad).is_err());
    }
}

#[test]
fn sheet_names_and_float_parameters_are_bounded_relative_strings() {
    let mut bytes = wire::words(&[8, 1, 7, 0x01010101, 0, 0, 0, 20, 8, 1, 13, 2.5f32.to_bits()]);
    bytes.extend(b"flap\0scale\0");
    let read = |data: &[u8]| super::sheet::read(data, &mut crate::Budget::default());
    let sheet = read(&bytes).unwrap().unwrap();
    let seq = &sheet.sequences[0];
    assert_eq!(seq.name, "flap");
    assert_eq!(seq.float_parameters, [("scale".to_string(), 2.5)]);
    assert!(seq.alpha_crop && seq.no_alpha && seq.no_color && seq.clamp);
    assert!(read(&bytes[..bytes.len() - 1]).is_err());
    for (at, word) in [
        (28, u32::MAX / 2),
        (32, 0x8000_0000),
        (36, u32::MAX),
        (40, 0x8000_0000),
        (44, f32::NAN.to_bits()),
    ] {
        let mut bad = bytes.clone();
        bad[at..at + 4].copy_from_slice(&word.to_le_bytes());
        assert!(read(&bad).is_err());
    }
    let mut unterminated = bytes[..48].to_vec();
    unterminated.extend([b'a'; 4097]);
    unterminated.push(0);
    assert!(read(&unterminated).is_err());
    assert!(
        super::sheet::read(
            &bytes,
            &mut crate::Budget::new(size_of::<super::VTexSequence>())
        )
        .is_err()
    );
}

#[test]
fn fallback_bitmap_and_out_of_line_radiance_require_valid_spans_and_budget() {
    let raw = [0xA5; 15];
    let mut sh = wire::words(&[8, 2]);
    sh.extend(wire::floats(&[-1.0, 4.5]));
    let mut file = wire::vtex_bytes(1, 1, 4, &[(1, raw.to_vec()), (5, sh)], &[0; 4]);
    // The second extra's declared size ends before its two coefficients.
    let second_row = 28 + 40 + 12;
    file[second_row + 8..second_row + 12].copy_from_slice(&8u32.to_le_bytes());
    let res = crate::Resource::parse(&file).unwrap();
    let mut budget = crate::Budget::new(23);
    let meta = TextureMeta::from_resource_in(&res, &mut budget).unwrap();
    assert_eq!(meta.fallback_bits.as_deref(), Some(raw.as_slice()));
    assert_eq!(
        meta.radiance_coefficients.as_deref(),
        Some([-1.0, 4.5].as_slice())
    );
    assert_eq!(budget.left(), 0);
    assert!(TextureMeta::from_resource_in(&res, &mut crate::Budget::new(22)).is_err());
    let sh_start = second_row + 12 + raw.len();
    for (at, value) in [
        (0, 4),
        (0, u32::MAX),
        (4, 3),
        (4, u32::MAX),
        (8, f32::INFINITY.to_bits()),
    ] {
        let mut bad = file.clone();
        bad[sh_start + at..sh_start + at + 4].copy_from_slice(&value.to_le_bytes());
        assert!(TextureMeta::read(&bad).is_err());
    }
    let large = wire::vtex_bytes(1, 1, 4, &[(1, vec![0; (1 << 20) + 1])], &[0; 4]);
    assert!(TextureMeta::read(&large).is_err());
}

#[test]
fn aliased_sheet_tables_share_the_image_and_parameter_limits() {
    let mut images = wire::words(&[
        8, 1, 0, 0, 24, 2, 0, 0, 0, 0, // sequence, two frames starting at 40
        0, 20, 32769, 0, 8, 32769, // both reference the image table at 64
    ]);
    images.resize(images.len() + 32769 * 32, 0);
    let err = super::sheet::read(&images, &mut crate::Budget::default()).unwrap_err();
    assert!(err.to_string().contains("too many images"));

    let mut parameters = wire::words(&[8, 17]);
    let table = 8 + 17 * 32;
    for sequence in 0..17 {
        let field = 8 + sequence * 32 + 24;
        parameters.extend(wire::words(&[0, 0, 0, 0, 0, 0, table - field, 1024]));
    }
    parameters.resize(parameters.len() + 1024 * 8, 0);
    let err = super::sheet::read(&parameters, &mut crate::Budget::default()).unwrap_err();
    assert!(err.to_string().contains("too many parameters"));
}

#[test]
fn rgba16f_texture_decodes_to_rgba8_and_png() {
    // 1x1 RGBA16F: [1.0, 0.5, 0.0, 1.0] in IEEE 754 binary16
    let pixel: Vec<u8> = [0x3C00u16, 0x3800, 0x0000, 0x3C00]
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect();
    let file = fixture([1, 1, 1], VTexFormat::Rgba16161616f, 0, &[&pixel], &[]);
    let tex = Texture::parse(&file).unwrap();
    let rgba = tex.to_rgba8().unwrap();
    assert_eq!(rgba, [255, 128, 0, 255]);
    let png = tex.to_png().unwrap();
    let decoder = png::Decoder::new(std::io::Cursor::new(&png));
    let reader = decoder.read_info().unwrap();
    assert_eq!((reader.info().width, reader.info().height), (1, 1));

    // Khronos KTX2 DFD requires binary32 -1.0/1.0 bounds even for 16-bit SFLOAT formats.
    let ktx = tex.to_ktx2(Encoding::Linear);
    let ktx_reader = ktx2::Reader::new(&ktx).unwrap();
    let idx = ktx_reader.header().index;
    let dfd =
        &ktx[idx.dfd_byte_offset as usize..(idx.dfd_byte_offset + idx.dfd_byte_length) as usize];
    // 4-byte totalSize + 24-byte basic descriptor header = 28 bytes before the 4 16-byte samples.
    let samples = &dfd[28..];
    assert_eq!(samples.len(), 64);
    for sample in samples.as_chunks::<16>().0 {
        assert_eq!(
            u32::from_le_bytes(sample[8..12].try_into().unwrap()),
            (-1.0f32).to_bits()
        );
        assert_eq!(
            u32::from_le_bytes(sample[12..16].try_into().unwrap()),
            1.0f32.to_bits()
        );
    }
}

#[test]
fn display_rect_crops_png_while_ktx2_keeps_stored_dimensions() {
    // 4x4 RGBA8 texture with EXTRA_METADATA (type 3) carrying display_rect = [2, 1].
    let mut pixels = Vec::with_capacity(4 * 4 * 4);
    for y in 0..4u8 {
        for x in 0..4u8 {
            pixels.extend_from_slice(&[x * 60, y * 60, 128, 255]);
        }
    }
    let mut meta_extra = vec![0u8; 6];
    meta_extra[2..4].copy_from_slice(&2u16.to_le_bytes());
    meta_extra[4..6].copy_from_slice(&1u16.to_le_bytes());
    let file = wire::vtex_bytes(4, 4, VTexFormat::Rgba8888.id(), &[(3, meta_extra)], &pixels);

    let tex = Texture::parse(&file).unwrap();
    assert_eq!((tex.width(), tex.height()), (4, 4));
    assert_eq!(tex.display_rect(), Some([2, 1]));

    let png = tex.to_png().unwrap();
    let decoder = png::Decoder::new(std::io::Cursor::new(&png));
    let mut reader = decoder.read_info().unwrap();
    assert_eq!((reader.info().width, reader.info().height), (2, 1));
    let mut decoded = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut decoded).unwrap();
    assert_eq!(&decoded[..info.buffer_size()], &pixels[..8]);

    let ktx = tex.to_ktx2(Encoding::Srgb);
    let ktx_reader = ktx2::Reader::new(&ktx).unwrap();
    assert_eq!(
        (
            ktx_reader.header().pixel_width,
            ktx_reader.header().pixel_height
        ),
        (4, 4)
    );
}

#[test]
fn non_finite_radiance_sh_keeps_texture_meta_strict_but_allows_mip_import() {
    let mut sh = wire::words(&[8, 2]);
    sh.extend(wire::floats(&[f32::NAN, 1.0]));
    let file = wire::vtex_bytes(
        1,
        1,
        VTexFormat::Rgba8888.id(),
        &[(5, sh)],
        &[10, 20, 30, 255],
    );
    assert!(TextureMeta::read(&file).is_err());

    let native = VTex::parse(&file).unwrap();
    assert_eq!(native.meta().radiance_coefficients, None);
    assert_eq!(native.mip(0).unwrap().data(), &[10, 20, 30, 255]);

    let tex = Texture::parse(&file).unwrap();
    assert_eq!(tex.to_rgba8().unwrap(), [10, 20, 30, 255]);
}
