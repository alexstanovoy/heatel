use crate::{
    Budget, Resource,
    bytes::Cursor,
    error::{Result, malformed},
};

use super::style::{ImageRef, MAX_IMAGES};

pub(super) const MAX_SOURCE_BYTES: usize = 16 << 20;

/// Kind of Panorama DATA. The script formats switched to plaintext at different versions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceKind {
    /// XML layout.
    Layout,
    /// Stylesheet.
    Style,
    /// JavaScript source.
    JavaScript,
    /// JavaScript emitted by the TypeScript compiler, including any inline source map.
    TypeScript,
    /// SVG markup.
    Svg,
}

impl SourceKind {
    fn name(self) -> &'static str {
        match self {
            Self::Layout => "vxml",
            Self::Style => "vcss",
            Self::JavaScript => "vjs",
            Self::TypeScript => "vts",
            Self::Svg => "vsvg",
        }
    }
}

/// The exact stored UTF-8 text and its optional image table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PanoramaSource<'a> {
    /// Entire payload following the envelope, or the entire DATA block for plaintext scripts.
    pub text: &'a str,
    /// The compiler's stored source checksum, absent in plaintext resources.
    pub crc32: Option<u32>,
    /// Image names and dimensions in wire order.
    pub images: Vec<ImageRef>,
}

/// Opens the text payload of a compiled Panorama resource using its kind and resource version.
pub fn source_from_resource<'a>(
    resource: &Resource<'a>,
    kind: SourceKind,
    budget: &mut Budget,
) -> Result<PanoramaSource<'a>> {
    let what = kind.name();
    let data = resource
        .block(b"DATA")
        .ok_or_else(|| malformed(what, "missing DATA block"))?;
    read_source(data, resource.version(), kind, budget)
}

fn read_source<'a>(
    data: &'a [u8],
    version: u16,
    kind: SourceKind,
    budget: &mut Budget,
) -> Result<PanoramaSource<'a>> {
    let what = kind.name();
    if data.len() > 2 * MAX_SOURCE_BYTES {
        return Err(malformed(what, "oversized Panorama DATA"));
    }
    let plain = matches!(kind, SourceKind::JavaScript) && version >= 4
        || matches!(kind, SourceKind::TypeScript) && version >= 2;
    let mut cursor = Cursor::new(data, what);
    let mut images = Vec::new();
    let crc32 = if plain {
        None
    } else {
        let crc = cursor.u32()?;
        let count = usize::from(cursor.u16()?);
        if count > MAX_IMAGES {
            return Err(malformed(what, "too many image references"));
        }
        let image_crc =
            version >= 3 || (version == 0 && unversioned_image_crc(&cursor, count, crc));
        let min_entry = if image_crc { 9 } else { 5 };
        if count > cursor.remaining() / min_entry {
            return Err(malformed(what, "truncated image table"));
        }
        budget.slots::<ImageRef>(count)?;
        images.reserve_exact(count);
        for _ in 0..count {
            let name = cursor.cstr()?;
            let width = cursor.u16()?;
            let height = cursor.u16()?;
            let crc32 = if image_crc { cursor.u32()? } else { 0 };
            images.push(ImageRef {
                path: budget.text(name)?,
                width,
                height,
                crc32,
            });
        }
        Some(crc)
    };
    if cursor.remaining() > MAX_SOURCE_BYTES {
        return Err(malformed(what, "source text exceeds 16 MiB"));
    }
    let text =
        std::str::from_utf8(cursor.rest()).map_err(|_| malformed(what, "source is not UTF-8"))?;
    Ok(PanoramaSource {
        text,
        crc32,
        images,
    })
}

// Both the old CRC-free layout and unversioned resources with modern entries use
// version zero. A valid source checksum disambiguates the payload boundaries.
fn unversioned_image_crc(cursor: &Cursor<'_>, count: usize, source_crc: u32) -> bool {
    let tail = |image_crc: bool| {
        let mut scan = cursor.clone();
        for _ in 0..count {
            scan.cstr().ok()?;
            scan.take(if image_crc { 8 } else { 4 }).ok()?;
        }
        std::str::from_utf8(scan.rest()).ok()
    };
    if count == 0 {
        return false;
    }
    match (tail(false), tail(true)) {
        (Some(older), Some(_)) => crc32fast::hash(older.as_bytes()) != source_crc,
        (None, Some(_)) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_panorama_entry_points_charge_the_resource_table() {
        use crate::panorama::{read_layout_in, read_style_in};
        use crate::resource::Block;
        for layout in [false, true] {
            let mut data = vec![0; 6];
            if layout {
                data.extend_from_slice(b"<root/>");
            }
            let mut file = ((28 + data.len()) as u32).to_le_bytes().to_vec();
            file.extend([12, 0, 2, 0]);
            file.extend([8u32, 1].into_iter().flat_map(u32::to_le_bytes));
            file.extend(b"DATA");
            file.extend(
                [8, data.len() as u32]
                    .into_iter()
                    .flat_map(u32::to_le_bytes),
            );
            file.extend(data);
            let resource = Resource::parse(&file).unwrap();
            let mut parsed = Budget::default();
            let mut whole = Budget::default();
            if layout {
                crate::panorama::layout_from_resource(&resource, &mut parsed).unwrap();
                read_layout_in(&file, &mut whole).unwrap();
            } else {
                crate::panorama::style_from_resource(&resource, &mut parsed).unwrap();
                read_style_in(&file, &mut whole).unwrap();
            }
            assert_eq!(whole.spent(), parsed.spent() + size_of::<Block>());
        }
    }

    #[test]
    fn image_table_ends_before_source_in_each_envelope_version() {
        for version in [2, 3] {
            let mut data = vec![0; 4];
            data.extend(1u16.to_le_bytes());
            data.extend(b"icon\0");
            data.extend(30u16.to_le_bytes());
            data.extend(40u16.to_le_bytes());
            if version == 3 {
                data.extend(99u32.to_le_bytes());
            }
            for end in 0..data.len() {
                assert!(
                    read_source(
                        &data[..end],
                        version,
                        SourceKind::Style,
                        &mut Budget::default()
                    )
                    .is_err()
                );
            }
            data.extend(b"Panel {}");
            let source =
                read_source(&data, version, SourceKind::Style, &mut Budget::default()).unwrap();
            assert_eq!(source.text, "Panel {}");
            assert_eq!(
                source.images,
                [ImageRef {
                    path: "icon".into(),
                    width: 30,
                    height: 40,
                    crc32: if version == 3 { 99 } else { 0 }
                }]
            );
            assert!(read_source(&data, version, SourceKind::Style, &mut Budget::new(1)).is_err());
        }
    }

    #[test]
    fn unversioned_images_use_the_checksum_to_locate_the_exact_source() {
        let text = b"Panel{}";
        for image_crc in [None, Some(0x42424242u32)] {
            let mut data = crc32fast::hash(text).to_le_bytes().to_vec();
            data.extend(1u16.to_le_bytes());
            data.extend(b"icon\0");
            data.extend([16, 0, 16, 0]);
            if let Some(crc) = image_crc {
                data.extend(crc.to_le_bytes());
            }
            data.extend(text);
            let source = read_source(&data, 0, SourceKind::Style, &mut Budget::default()).unwrap();
            assert_eq!(source.text.as_bytes(), text);
            assert_eq!(source.images[0].crc32, image_crc.unwrap_or(0));
        }
    }

    #[test]
    fn scripts_and_svg_preserve_exact_payload_and_envelope_version() {
        let script = b"\"use strict\";\n//# sourceMappingURL=data:application/json;base64,e30=\n";
        for (kind, version) in [(SourceKind::TypeScript, 2), (SourceKind::JavaScript, 4)] {
            let source = read_source(script, version, kind, &mut Budget::new(0)).unwrap();
            assert_eq!(source.text.as_bytes(), script);
            assert_eq!(source.crc32, None);
            assert!(read_source(&[255], version, kind, &mut Budget::default()).is_err());
        }
        for (kind, version, data) in [
            (SourceKind::JavaScript, 3, script.as_slice()),
            (SourceKind::Svg, 2, b"<svg><path/></svg>\n".as_slice()),
        ] {
            let crc = crc32fast::hash(data);
            let mut wrapped = crc.to_le_bytes().to_vec();
            wrapped.extend([0; 2]);
            wrapped.extend(data);
            let source = read_source(&wrapped, version, kind, &mut Budget::default()).unwrap();
            assert_eq!(source.text.as_bytes(), data);
            assert_eq!(source.crc32, Some(crc));
        }
    }
}
