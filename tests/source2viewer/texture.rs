//! Cases from VRF TextureTest, ValidOutput, and the paired reference PNGs.

use heatel::texture::{
    EmbeddedImage, Encoding, PixelFormat, Rgba8Options, Role, TextureMeta, VTex, VTexFormat,
    embedded_image,
};
use heatel::{Resource, Texture, export::ExportedTexture};

use super::{conformance::png_rgba8, vrf};

fn native(fixture: &str) -> VTex {
    VTex::parse(&vrf(fixture)).unwrap_or_else(|error| panic!("{fixture}: native texture: {error}"))
}

// Older compilers size extra 4 as its 12-byte header. Its offset locates a separate table.
// Include that table in the declared span for tests focused on texels or sheet semantics.
pub(super) fn with_inline_mip_table(mut bytes: Vec<u8>) -> Vec<u8> {
    let (record, start, _) = data_extra(&bytes, 4);
    let word = |at| u32::from_le_bytes(bytes[at..at + 4].try_into().expect("VTEX mip size table"));
    let size = 4 + word(start + 4) + 4 * word(start + 8);
    bytes[record + 8..record + 12].copy_from_slice(&size.to_le_bytes());
    bytes
}

fn assert_mip_chain(
    fixture: &str,
    format: VTexFormat,
    pixel: PixelFormat,
    width: u32,
    height: u32,
    levels: u8,
) {
    let texture = native(fixture);
    let meta = texture.meta();
    assert_eq!(
        (meta.format, texture.pixel_format()),
        (format, pixel),
        "{fixture}: native format"
    );
    assert_eq!(
        (meta.width, meta.height, meta.mip_count),
        (width, height, levels),
        "{fixture}: header dimensions and mip count"
    );
    for level in 0..levels {
        let mip = texture.mip(level).expect("authored mip");
        let expected = [(width >> level).max(1), (height >> level).max(1), 1];
        assert_eq!(
            mip.dimensions(),
            expected,
            "{fixture}: mip {level} dimensions"
        );
        let image = mip.image(0, 0).expect("native image");
        assert_eq!(
            Some(image.len()),
            pixel.level_size(expected[0], expected[1]),
            "{fixture}: mip {level} byte count"
        );
    }
    assert!(
        texture.mip(levels).is_none(),
        "{fixture}: no phantom mip after the authored chain"
    );
}

macro_rules! mip_cases {
    ($($name:ident: $fixture:literal, $format:ident, $pixel:ident, $width:literal, $height:literal, $levels:literal;)*) => {
        $(
            #[test]
            #[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
            fn $name() {
                assert_mip_chain(concat!("Textures/", $fixture, ".vtex_c"), VTexFormat::$format, PixelFormat::$pixel, $width, $height, $levels);
            }
        )*
    };
}

mip_cases! {
    s2v_wave5_texture_bc1_cube_mip_chain: "DXT1_dota_default_cube_tga_c95513b9", Dxt1, Bc1, 256, 256, 1;
    s2v_wave5_texture_bc3_atlas_mip_chain: "DXT5_lava_drops_sheet", Dxt5, Bc3, 32, 32, 2;
    s2v_wave5_texture_bc4_mip_chain: "ATI1N_testgrid_morph_vmat_g_tsquishambientocclusion_57d513e", Ati1n, Bc4, 4, 4, 1;
    s2v_wave5_texture_bc5_lz4_mip_chain: "ATI2N_hotel_tarp_001_freedom_psd_993397bd", Ati2n, Bc5, 512, 512, 8;
    s2v_wave5_texture_bc6h_cube_mip_chain: "BC6H", Bc6h, Bc6h, 1024, 1024, 9;
    s2v_wave5_texture_bc7_mip_chain: "BC7_testgrid_color_tga_2d6cc34", Bc7, Bc7, 512, 512, 8;
    s2v_wave5_texture_etc2_rgb_lz4_mip_chain: "ETC2_banner_s0_lvl0_color_psd_953a8d49", Etc2, Etc2Rgb, 128, 64, 5;
    s2v_wave5_texture_etc2_eac_rgba_mip_chain: "ETC2_EAC_areafootprint_border_vmat_g_tcolorb_51d676ae", Etc2Eac, Etc2Rgba, 4, 4, 1;
    s2v_wave5_texture_i8_mip_chain: "I8", I8, R8, 32, 32, 1;
    s2v_wave5_texture_rg1616_mip_chain: "RG1616", Rg1616, Rg16, 256, 256, 1;
    s2v_wave5_texture_r8_unorm_mip_chain: "R8_UNORM_default_tga_75b4d188", R8Unorm, R8, 1, 1, 1;
    s2v_wave5_texture_rgba8_mip_chain: "RGBA8888_red_large_on_png", Rgba8888, Rgba8, 330, 70, 1;
    s2v_wave5_texture_bgra8_mip_chain: "BGRA8888_cancel_search_png", Bgra8888, Rgba8, 38, 37, 1;
    s2v_wave5_texture_rgba16f_cube_mip_chain: "RGBA16161616F", Rgba16161616f, Rgba16f, 8, 8, 4;
    s2v_wave5_texture_r32f_mip_chain: "R32F", R32f, R32f, 1800, 11, 1;
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_texture_legacy_v0_dxt1() {
    assert_mip_chain(
        "Textures/DXT1_v0_800corner.vtex_c",
        VTexFormat::Dxt1,
        PixelFormat::Bc1,
        8,
        8,
        2,
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_texture_cube_preserves_six_faces_in_source_order() {
    let texture = native("Textures/cubemap.vtex_c");
    assert!(texture.meta().flags.is_cube());
    let mip = texture.mip(0).expect("RGBA16F mip zero");
    let face_bytes = 8 * 8 * 8;
    assert_eq!(mip.data().len(), 6 * face_bytes);
    for face in 0..6 {
        let start = face as usize * face_bytes;
        assert_eq!(
            mip.image(0, face),
            Some(&mip.data()[start..start + face_bytes])
        );
    }
    assert!(mip.image(0, 6).is_none());
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_texture_volume_has_source_flag_and_slice() {
    let texture = native("Textures/RGBA8888_volume_qop_tcolorwarp3d.vtex_c");
    assert!(texture.meta().flags.is_volume());
    let mip = texture.mip(0).expect("volume mip");
    assert_eq!(mip.dimensions(), [1, 1, 1]);
    assert_eq!(mip.image(0, 0).expect("volume slice").len(), 4);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_texture_bc6h_black_cube_decodes_to_linear_float() {
    let texture = VTex::parse(&with_inline_mip_table(vrf("Textures/BC6H.vtex_c")))
        .expect("BC6H with a contiguous mip size table");
    let mip = texture.mip(8).expect("smallest HDR cube mip");
    for face in 0..6 {
        let pixels = mip
            .decode_linear_rgba32f(0, face, None)
            .expect("linear BC6H");
        assert_eq!(
            pixels,
            [[0.0, 0.0, 0.0, 1.0]; 16],
            "BC6H face {face}: black endpoints and implicit alpha"
        );
    }
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_texture_rgba16f_decodes_half_float_channels_exactly() {
    let texture = native("Textures/RGBA16161616F.vtex_c");
    let mip = texture.mip(0).expect("native half-float level");
    // The first texel of this cube face has half-float words 0x3800, 0x3800, 0x3800, 0.
    let pixels = mip
        .decode_linear_rgba32f(0, 0, None)
        .expect("linear half-float RGBA");
    assert_eq!(pixels.len(), 64);
    assert_eq!(pixels[0], [0.5, 0.5, 0.5, 0.0]);
}

fn assert_reference_samples(fixture: &str, level: u8, samples: &[((usize, usize), &[u8])]) {
    let texture = native(fixture);
    let mip = texture.mip(level).expect("reference mip");
    let [width, height, _] = mip.dimensions();
    let pixels = mip
        .decode_rgba8(0, 0, Rgba8Options::default())
        .expect("EAC pixels");
    assert_eq!(pixels.len(), (width * height * 4) as usize);
    for &((x, y), expected) in samples {
        let offset = (y * width as usize + x) * 4;
        let actual = &pixels[offset..offset + expected.len()];
        assert!(
            actual
                .iter()
                .zip(expected)
                .all(|(&actual, &expected)| actual.abs_diff(expected) <= 1),
            "{fixture} mip {level} pixel ({x}, {y}) expected channels {expected:?} within one quantization step, got {actual:?}"
        );
        assert_eq!(pixels[offset + 3], 255, "{fixture}: alpha at ({x}, {y})");
    }
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_texture_r11_eac_gradient_matches_vrf_red_channel() {
    let fixture = "Textures/R11_EAC_gradient.vtex_c";
    assert_eq!(native(fixture).meta().mip_count, 5);
    // VRF's preview replicates red to grey. This native reader exposes the R11 channel.
    assert_reference_samples(
        fixture,
        0,
        &[
            ((0, 0), &[0]),
            ((63, 63), &[255]),
            ((44, 22), &[242]),
            ((32, 50), &[13]),
        ],
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_texture_rg11_eac_gradient_matches_vrf_texels() {
    assert_reference_samples(
        "Textures/RG11_EAC_gradient.vtex_c",
        0,
        &[
            ((0, 0), &[0, 255, 0]),
            ((63, 63), &[255, 0, 0]),
            ((44, 22), &[242, 77, 0]),
            ((32, 50), &[13, 5, 0]),
        ],
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_texture_rg11_eac_decodes_smallest_non_aligned_mip() {
    let fixture = "Textures/RG11_EAC_nonaligned.vtex_c";
    assert_eq!(
        native(fixture).mip(5).expect("smallest mip").dimensions(),
        [1, 1, 1]
    );
    assert_reference_samples(fixture, 5, &[((0, 0), &[111, 97, 0])]);
}

fn assert_png_matches_reference(fixture: &str, reference: &str, tolerance: u8) {
    let texture =
        Texture::parse(&vrf(fixture)).unwrap_or_else(|error| panic!("{fixture}: {error}"));
    let (width, height, pixels) = png_rgba8(&texture.to_png().expect("PNG export"));
    let (expected_width, expected_height, expected) = png_rgba8(&vrf(reference));
    assert_eq!(
        (width, height),
        (expected_width, expected_height),
        "{fixture}: PNG dimensions"
    );
    for (index, (actual, expected)) in pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(expected.as_chunks::<4>().0)
        .enumerate()
    {
        let transparent = actual[3] == 0 && expected[3] == 0;
        assert!(
            actual[3].abs_diff(expected[3]) <= tolerance
                && (transparent
                    || actual[..3]
                        .iter()
                        .zip(&expected[..3])
                        .all(|(&a, &b)| a.abs_diff(b) <= tolerance)),
            "{fixture}: PNG pixel {index} differs from {reference}: {actual:?} vs {expected:?}"
        );
    }
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_texture_bgra8_png_matches_vrf_channel_order() {
    assert_png_matches_reference(
        "Textures/BGRA8888_cancel_search_png.vtex_c",
        "Textures/BGRA8888_cancel_search_png.png",
        0,
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_texture_rgba8_png_matches_vrf_pixels() {
    let fixture = "Textures/RGBA8888_red_large_on_png.vtex_c";
    let bytes = vrf(fixture);
    let texture = Texture::parse(&bytes).expect("RGBA8888 source");
    let (width, height, pixels) = png_rgba8(&texture.to_png().expect("PNG export"));
    assert_eq!((width, height), (330, 70));
    // VRF DecodeRGBA8888 preserves the RGBA source channels when displaying them.
    let source = Resource::parse(&bytes)
        .expect("RGBA8888 resource")
        .trailing();
    assert!(
        pixels == source,
        "{fixture}: PNG RGBA texels changed from the source"
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_texture_embedded_png_matches_vrf_pixels() {
    assert_png_matches_reference(
        "Textures/PNG_RGBA8888_dynamic_images_ti7_sentinel.vtex_c",
        "Textures/PNG_RGBA8888_dynamic_images_ti7_sentinel.png",
        0,
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_texture_bc3_normal_png_matches_vrf_pixels() {
    let path = "Textures/DXT5_mod_dire_lava_000b_vmat_g_tnormal1_5a28bd86";
    let texture = Texture::parse(&vrf(&format!("{path}.vtex_c"))).expect("DXT5nm source");
    let (width, height, pixels) = png_rgba8(&texture.to_png().expect("normal PNG export"));
    let (expected_width, expected_height, packed) = png_rgba8(&vrf(&format!("{path}.png")));
    assert_eq!((width, height), (expected_width, expected_height));
    // The comparison PNG has DXT5nm's packed channels. VRF Auto swaps R/A before reconstructing Z.
    let normals = pixels.as_chunks::<4>().0;
    for (index, (actual, &[red, green, _, alpha])) in
        normals.iter().zip(packed.as_chunks::<4>().0).enumerate()
    {
        assert_eq!(
            [actual[0], actual[1], actual[3]],
            [alpha, green, red],
            "{path}: exported XY and unused alpha at texel {index}"
        );
    }
    assert_normal_z(&pixels, path);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_texture_embedded_jpeg_returns_original_stream() {
    let bytes = vrf("Textures/JPEG_DXT5_halloween_jpg.vtex_c");
    let Some(EmbeddedImage::Jpeg(jpeg)) = embedded_image(&bytes).expect("embedded JPEG metadata")
    else {
        panic!("JPEG_DXT5_halloween_jpg.vtex_c must carry a JPEG stream");
    };
    assert!(jpeg.starts_with(b"\xff\xd8"));
    assert!(jpeg.ends_with(b"\xff\xd9"));
    assert_eq!(
        jpeg,
        Resource::parse(&bytes).expect("JPEG resource").trailing()
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_texture_embedded_webp_returns_riff_payload() {
    for fixture in ["Textures/WEBP_RGBA8888.vtex_c", "Textures/WEBP_DXT5.vtex_c"] {
        let bytes = vrf(fixture);
        let Some(EmbeddedImage::Webp(webp)) =
            embedded_image(&bytes).expect("embedded WebP metadata")
        else {
            panic!("{fixture} must carry a WebP stream");
        };
        let length = u32::from_le_bytes(webp[4..8].try_into().expect("WebP RIFF length"));
        assert_eq!(&webp[8..12], b"WEBP", "{fixture}");
        assert_eq!(length as usize + 8, webp.len(), "{fixture}: WebP RIFF size");
    }
}

const BC5_NORMAL: &str = "Textures/ATI2N_hotel_tarp_001_freedom_psd_993397bd.vtex_c";

fn assert_normal_z(pixels: &[u8], fixture: &str) {
    let mut strongest_z = 0;
    for (index, &[red, green, blue, _]) in pixels.as_chunks::<4>().0.iter().enumerate() {
        let signed = |sample| f64::from(sample) * (2.0 / 255.0) - 1.0;
        let (x, y) = (signed(red), signed(green));
        let expected = (127.5 * (1.0 + (1.0 - x * x - y * y).max(0.0).sqrt())).round() as u8;
        assert!(
            blue.abs_diff(expected) <= 1,
            "{fixture}: tangent normal texel {index} RGB [{red}, {green}, {blue}] requires positive Z encoded as {expected}"
        );
        strongest_z = strongest_z.max(blue);
    }
    assert!(
        strongest_z > 200,
        "{fixture}: reference is predominantly facing outward"
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_texture_bc5_native_normal_reconstructs_positive_z() {
    let texture = VTex::parse(&with_inline_mip_table(vrf(BC5_NORMAL)))
        .expect("BC5 with a contiguous mip size table");
    let pixels = texture
        .mip(0)
        .expect("BC5 mip")
        .decode_rgba8(
            0,
            0,
            Rgba8Options {
                reconstruct_normal_z: true,
                ..Rgba8Options::default()
            },
        )
        .expect("BC5 normal pixels");
    assert_normal_z(&pixels, BC5_NORMAL);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave1_texture_bc5_normal_png_reconstructs_positive_z() {
    let texture =
        Texture::parse(&with_inline_mip_table(vrf(BC5_NORMAL))).expect("BC5 interchange source");
    let exported = ExportedTexture {
        vtex: BC5_NORMAL.into(),
        uri: "normal.png".into(),
        pack: None,
        role: Role::Normal,
    };
    let (_, _, pixels) = png_rgba8(
        &exported
            .to_png(&texture)
            .expect("standalone normal map PNG"),
    );
    assert_normal_z(&pixels, BC5_NORMAL);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_texture_hemi_oct_normal_png_unpacks_authored_xy_and_roughness() {
    let fixture = "Textures/HemiOct_dark_grey_bk_tnormal.vtex_c";
    let bytes = vrf(fixture);
    let texture = Texture::parse(&bytes).expect("BC7 normal/roughness source");
    let source = Resource::parse(&bytes).expect("BC7 resource").trailing();
    let mut packed = [0; 16];
    texture2ddecoder::decode_bc7_block(source, &mut packed);
    let export = ExportedTexture {
        vtex: fixture.into(),
        uri: "normal.png".into(),
        pack: None,
        role: Role::Normal,
    };
    let (width, height, pixels) = png_rgba8(&export.to_png(&texture).expect("normal map PNG"));
    assert_eq!((width, height), (4, 4));
    for (index, (packed, pixel)) in packed
        .into_iter()
        .zip(pixels.as_chunks::<4>().0)
        .enumerate()
    {
        // VRF HemiOctIsoRoughness_RG_B keeps roughness from blue in alpha and unfolds XY.
        let [roughness, g, r, _] = packed.to_le_bytes();
        let x = (f64::from(r) + f64::from(g) - 256.0) / 255.0;
        let y = (f64::from(r) - f64::from(g)) / 255.0;
        let z = 1.0 - x.abs() - y.abs();
        let length = (x * x + y * y + z * z).sqrt();
        let [r, g, b] = [x, y, z].map(|value| (127.5 * (1.0 + value / length)).round() as u8);
        let expected = [r, g, b, roughness];
        assert!(
            pixel
                .iter()
                .zip(expected)
                .all(|(&actual, expected)| actual.abs_diff(expected) <= 1),
            "{fixture}: HemiOct and per-mip roughness for texel {index} must unpack to {expected:?}, got {pixel:?}"
        );
    }
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_texture_ktx2_keeps_bc7_mip_blocks() {
    let fixture = "Textures/BC7_testgrid_color_tga_2d6cc34.vtex_c";
    let texture = Texture::parse(&vrf(fixture)).expect("BC7 source");
    let bytes = texture.to_ktx2(Encoding::Srgb);
    let output = ktx2::Reader::new(&bytes).expect("standalone native KTX2");
    let header = output.header();
    assert_eq!(header.format, Some(ktx2::Format::BC7_SRGB_BLOCK));
    assert_eq!(
        (
            header.pixel_width,
            header.pixel_height,
            header.face_count,
            header.level_count
        ),
        (512, 512, 1, 8)
    );
    for (index, (actual, expected)) in output.levels().zip(texture.mips()).enumerate() {
        assert!(
            actual.data == expected,
            "{fixture}: BC7 mip {index} changed in KTX2"
        );
    }
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_texture_extra_display_rect_preserves_authored_extent() {
    let fixture = "Textures/DXT5_announcer_axe_png.vtex_c";
    let meta = TextureMeta::read(&vrf(fixture)).expect("metadata extra");
    assert_eq!(
        meta.display_rect,
        Some([256, 170]),
        "{fixture}: VRF-valid display rectangle"
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_texture_sheet_rectangles_preserve_crop_and_cells() {
    let texture = native("Textures/DXT5_lava_drops_sheet.vtex_c");
    let sheet = texture.meta().sheet.as_ref().expect("sheet extra");
    assert_eq!(sheet.sequences.len(), 4);
    let texels = |rect: [f32; 4]| {
        let bounds = rect.map(|coord| coord * 32.0);
        [
            bounds[0].floor(),
            bounds[1].floor(),
            bounds[2].ceil(),
            bounds[3].ceil(),
        ]
        .map(|p| p as u32)
    };
    for (index, cropped, uncropped) in [
        (0, [0, 4, 16, 12], [0, 0, 16, 16]),
        (3, [16, 18, 32, 30], [16, 16, 32, 32]),
    ] {
        let cell = sheet.sequences[index].frames[0].images[0];
        assert_eq!(texels(cell.cropped), cropped);
        assert_eq!(texels(cell.uncropped), uncropped);
    }
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_texture_sheet_preserves_multiple_frames_and_timing() {
    let texture = VTex::parse(&with_inline_mip_table(vrf(
        "Textures/sheet_clamp_decal.vtex_c",
    )))
    .expect("sprite sheet with a contiguous mip size table");
    let sequences = &texture
        .meta()
        .sheet
        .as_ref()
        .expect("sheet with timing")
        .sequences;
    assert_eq!(sequences.len(), 2);
    let held = &sequences[0];
    let looped = &sequences[1];
    assert!(held.clamp);
    assert!(!looped.clamp);
    assert_eq!(held.frames.len(), 2);
    assert_eq!(looped.frames.len(), 2);
    assert_eq!(held.total_time, 3.0);
    assert_eq!(looped.total_time, 1.0);
}

fn patch_literal(bytes: &mut [u8], original: &[u8], replacement: &[u8]) {
    assert_eq!(original.len(), replacement.len());
    let mut offsets = bytes
        .windows(original.len())
        .enumerate()
        .filter_map(|(at, window)| (window == original).then_some(at));
    let at = offsets.next().expect("authored value in pinned fixture");
    assert!(offsets.next().is_none(), "authored value must be unique");
    bytes[at..at + original.len()].copy_from_slice(replacement);
}

fn assert_metadata_distinguishes(fixture: &str, original: &[u8], changed: &[u8], property: &str) {
    let original = TextureMeta::read(original).expect("original texture metadata");
    let changed = TextureMeta::read(changed).expect("texture metadata with one changed field");
    assert!(
        original != changed,
        "{fixture}: public texture metadata loses {property}"
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_texture_sheet_retains_authored_sequence_names() {
    let fixture = "Textures/sheet_named_sequences.vtex_c";
    let original = with_inline_mip_table(vrf(fixture));
    let mut changed = original.clone();
    patch_literal(&mut changed, b"embers_loop\0", b"embers_alt0\0");
    assert_metadata_distinguishes(
        fixture,
        &original,
        &changed,
        "the embers_loop sequence name",
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_texture_sheet_retains_decal_parameters() {
    let fixture = "Textures/sheet_clamp_decal.vtex_c";
    let original = with_inline_mip_table(vrf(fixture));
    let mut changed = original.clone();
    patch_literal(&mut changed, b"decalScale\0", b"decalShift\0");
    assert_metadata_distinguishes(
        fixture,
        &original,
        &changed,
        "the authored decalScale parameter",
    );
}

fn data_extra(bytes: &[u8], kind: u32) -> (usize, usize, usize) {
    let resource = Resource::parse(bytes).expect("texture resource");
    let block = resource
        .blocks()
        .iter()
        .find(|block| &block.kind == b"DATA")
        .expect("texture DATA block");
    let data = resource.block(b"DATA").expect("texture DATA");
    let word =
        |at| u32::from_le_bytes(data[at..at + 4].try_into().expect("VTEX extra header")) as usize;
    let table = 32 + word(32);
    for row in (table..table + word(36) * 12).step_by(12) {
        if word(row) == kind as usize {
            let record = block.offset as usize + row;
            return (record, record + 4 + word(row + 4), word(row + 8));
        }
    }
    panic!("pinned texture has no extra data of type {kind}");
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_texture_extra_preserves_fallback_bits() {
    let fixture = "Textures/DXT5_announcer_axe_png.vtex_c";
    let original = vrf(fixture);
    let mut changed = original.clone();
    let (_, start, length) = data_extra(&original, 1);
    assert_eq!(length, 1024, "VRF ValidOutput fallback bitmap size");
    changed[start] ^= 1;
    assert_metadata_distinguishes(fixture, &original, &changed, "the type 1 fallback bitmap");
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_texture_extra_preserves_cube_radiance_spherical_harmonics() {
    let fixture = "Textures/cubemap.vtex_c";
    let original = vrf(fixture);
    let mut changed = original.clone();
    let (_, start, _) = data_extra(&original, 5);
    let coeff_offset = u32::from_le_bytes(
        original[start..start + 4]
            .try_into()
            .expect("SH coefficient offset"),
    );
    let coeff_count = u32::from_le_bytes(
        original[start + 4..start + 8]
            .try_into()
            .expect("SH coefficient count"),
    );
    assert_eq!(
        coeff_count, 27,
        "one cube has nine SH coefficients per color channel"
    );
    let first = start + coeff_offset as usize;
    changed[first..first + 4].copy_from_slice(&0.25f32.to_le_bytes());
    assert_metadata_distinguishes(
        fixture,
        &original,
        &changed,
        "the 27 type 5 cubemap radiance SH coefficients",
    );
}
