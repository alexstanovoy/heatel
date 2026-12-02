//! Small independent readers for inspecting the serialized exports under test.
#![allow(dead_code)] // Each integration target uses only the assertions it needs.

use std::io::Cursor;

use serde_json::Value;

fn u32_le(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().expect("u32 field"))
}

pub fn glb_json(bytes: &[u8]) -> Value {
    assert!(bytes.len() >= 20, "GLB has a header and JSON chunk header");
    assert_eq!(&bytes[..4], b"glTF", "GLB magic");
    assert_eq!(u32_le(bytes, 4), 2, "GLB version");
    assert_eq!(u32_le(bytes, 8) as usize, bytes.len(), "GLB total length");
    assert_eq!(&bytes[16..20], b"JSON", "GLB first chunk type");
    let json_size = u32_le(bytes, 12) as usize;
    assert_eq!(json_size % 4, 0, "GLB JSON chunk alignment");
    let json = bytes
        .get(20..20 + json_size)
        .expect("GLB JSON chunk bounds");
    let document: Value = serde_json::from_slice(json).expect("GLB JSON document");
    assert_eq!(document["asset"]["version"], "2.0", "glTF asset version");
    document
}

pub fn assert_gltf_mesh_primitives(document: &Value) {
    let Some(meshes) = document.get("meshes") else {
        return;
    };
    let meshes = meshes.as_array().expect("glTF meshes must be an array");
    assert!(!meshes.is_empty(), "glTF meshes must be omitted when empty");
    for (index, mesh) in meshes.iter().enumerate() {
        assert!(
            mesh["primitives"]
                .as_array()
                .is_some_and(|rows| !rows.is_empty()),
            "glTF meshes[{index}].primitives must contain at least one primitive"
        );
    }
}

pub fn assert_gltf_buffers(document: &Value) {
    let Some(buffers) = document.get("buffers") else {
        return;
    };
    let buffers = buffers.as_array().expect("glTF buffers must be an array");
    assert!(
        !buffers.is_empty(),
        "glTF buffers must be omitted when empty"
    );
    for (index, buffer) in buffers.iter().enumerate() {
        assert!(
            buffer["byteLength"].as_u64().is_some_and(|size| size > 0),
            "glTF buffers[{index}].byteLength must be positive, got {}",
            buffer["byteLength"]
        );
    }
}

pub fn assert_basisu_bindings(document: &Value) {
    const EXTENSION: &str = "KHR_texture_basisu";
    let declares = |key| {
        document[key]
            .as_array()
            .is_some_and(|extensions| extensions.iter().any(|entry| entry == EXTENSION))
    };
    let images = document["images"].as_array().expect("glTF images");
    let textures = document["textures"].as_array().expect("glTF textures");
    let is_ktx2 = |image: &Value| {
        image["mimeType"] == "image/ktx2"
            || image["uri"]
                .as_str()
                .is_some_and(|uri| uri.ends_with(".ktx2"))
    };
    assert!(images.iter().any(is_ktx2), "glTF must carry a KTX2 image");
    assert!(
        declares("extensionsUsed"),
        "KTX2 requires {EXTENSION} in extensionsUsed"
    );

    let mut bound = Vec::new();
    for (index, texture) in textures.iter().enumerate() {
        if let Some(source) = texture["source"].as_u64() {
            let image = images
                .get(source as usize)
                .expect("core texture source index");
            assert!(
                !is_ktx2(image),
                "glTF textures[{index}].source refers to KTX2 through the core binding"
            );
        }
        if let Some(extension) = texture["extensions"].get(EXTENSION) {
            let source = extension["source"]
                .as_u64()
                .expect("Basis extension source index") as usize;
            let image = images
                .get(source)
                .expect("Basis texture source index in images");
            assert!(
                is_ktx2(image),
                "Basis texture source must point to a KTX2 image"
            );
            assert!(
                texture.get("source").is_some() || declares("extensionsRequired"),
                "KTX2 without a core fallback requires {EXTENSION} in extensionsRequired"
            );
            bound.push(source);
        }
    }
    for (index, image) in images
        .iter()
        .enumerate()
        .filter(|(_, image)| is_ktx2(image))
    {
        assert!(
            bound.contains(&index),
            "glTF textures must bind KTX2 image {index} ({image}) through {EXTENSION}"
        );
    }
}

/// First forward loop's start and inclusive end samples in a RIFF `smpl` chunk.
pub fn wav_sample_loop(bytes: &[u8]) -> Option<(u32, u32)> {
    assert!(bytes.len() >= 12, "RIFF/WAVE header");
    assert_eq!(&bytes[..4], b"RIFF", "WAV RIFF magic");
    assert_eq!(&bytes[8..12], b"WAVE", "RIFF WAVE form type");
    let end = u32_le(bytes, 4) as usize + 8;
    let mut chunks = bytes.get(12..end).expect("WAV RIFF extent");
    while chunks.len() >= 8 {
        let length = u32_le(chunks, 4) as usize;
        let chunk = chunks.get(8..8 + length).expect("WAV chunk extent");
        if &chunks[..4] == b"smpl" {
            assert!(chunk.len() >= 36, "RIFF smpl header");
            let count = u32_le(chunk, 28) as usize;
            let loops = chunk
                .get(36..36 + count * 24)
                .expect("RIFF smpl loop records");
            return loops
                .as_chunks::<24>()
                .0
                .iter()
                .find(|record| u32_le(*record, 4) == 0)
                .map(|record| (u32_le(record, 8), u32_le(record, 12)));
        }
        let next = (8 + length).next_multiple_of(2);
        if next > chunks.len() && chunk.len() + 8 == chunks.len() {
            break; // No further chunks follow an unpadded final payload.
        }
        chunks = chunks.get(next..).expect("WAV chunk padding");
    }
    None
}

pub fn png_rgba8(bytes: &[u8]) -> (u32, u32, Vec<u8>) {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(
        png::Transformations::normalize_to_color8() | png::Transformations::ALPHA,
    );
    let mut reader = decoder.read_info().expect("PNG header");
    let mut pixels = vec![0; reader.output_buffer_size().expect("PNG pixel count")];
    let info = reader.next_frame(&mut pixels).expect("PNG pixel data");
    pixels.truncate(info.buffer_size());
    match info.color_type {
        png::ColorType::Rgba => {}
        png::ColorType::Rgb => {
            pixels = pixels
                .as_chunks::<3>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[1], p[2], 255])
                .collect();
        }
        png::ColorType::GrayscaleAlpha => {
            pixels = pixels
                .as_chunks::<2>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[0], p[0], p[1]])
                .collect();
        }
        png::ColorType::Grayscale => {
            pixels = pixels.into_iter().flat_map(|c| [c, c, c, 255]).collect();
        }
        png::ColorType::Indexed => panic!("PNG still has indexed pixels after expansion"),
    }
    (info.width, info.height, pixels)
}
