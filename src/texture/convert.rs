//! Pixel transforms recorded in the texture compiler's special dependencies.

use super::format::{PixelFormat, Stored};
use crate::budget::Budget;
use crate::bytes::Cursor;
use crate::error::{Result, malformed};
use crate::resource::Resource;

const YCOCG: &str = "Texture Compiler Version Image YCoCg Conversion";
const NORMALS: &str = "Texture Compiler Version Image NormalizeNormals";
const HEMI_OCT: &str = "Texture Compiler Version Mip HemiOctNormal";
const HEMI_OCT_ISO: &str = "Texture Compiler Version Mip HemiOctIsoRoughness_RG_B";
const HEMI_OCT_ANISO: &str = "Texture Compiler Version Mip HemiOctAnisoRoughness";
const ANISO_ROUGHNESS: &str = "Texture Compiler Version Mip AnisoRoughness_RG";

/// What the stored channels of a texture represent, as its texture compiler packed them. A GPU
/// shader undoes the packing when it samples the texture as stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TextureContent {
    /// Red, green, blue and alpha.
    Colour,
    /// Colour as luma in alpha, chroma in red and green, a scale in blue.
    YCoCg,
    /// A normal's x in alpha and y in green.
    Normal,
    /// Hemi-octahedral tangent normal in RG, optionally with roughness in blue.
    HemiOct {
        /// Whether the texture's blue (roughness) is the alpha of the unpacked texels.
        blue_to_alpha: bool,
    },
}

impl TextureContent {
    /// What the texture compiler was told to do with the image, read from the resource's edit
    /// info: the description and compiler strings in the old `REDI` records or the new
    /// `RED2` KV3 list.
    pub(super) fn of(resource: &Resource<'_>, stored: Stored, budget: &mut Budget) -> Result<Self> {
        let format = match stored {
            Stored::Bgra8 => PixelFormat::Rgba8,
            Stored::Plain(
                format @ (PixelFormat::Rgba8
                | PixelFormat::Bc1
                | PixelFormat::Bc3
                | PixelFormat::Bc5
                | PixelFormat::Bc7
                | PixelFormat::Etc2Rgb
                | PixelFormat::Etc2Rgba),
            ) => format,
            _ => return Ok(Self::Colour),
        };
        let mut processors = Processors::default();
        if let Some(redi) = resource.block(b"REDI") {
            processors.read_legacy(redi, budget)?;
        }
        if let Some(edit) = resource.kv3_in(b"RED2", budget) {
            let edit = edit?;
            let deps = edit.root.array("m_SpecialDependencies");
            if deps.len() > MAX_PROCESSORS {
                return Err(malformed("vtex", "too many texture compiler dependencies"));
            }
            for dep in deps {
                if dep
                    .get("m_CompilerIdentifier")
                    .is_none_or(|id| id.as_str() == Some("CompileTexture"))
                    && let Some(name) = dep.str_field("m_String")
                {
                    processors.record(name);
                }
            }
        }
        Ok(processors.content(format))
    }

    pub(super) fn is_normal(self) -> bool {
        matches!(self, Self::Normal | Self::HemiOct { .. })
    }

    pub(super) fn unpack(self, [r, g, b, a]: [u8; 4]) -> [u8; 4] {
        match self {
            Self::Colour => [r, g, b, a],
            Self::YCoCg => ycocg(r, g, b, a),
            Self::Normal => normal(r, g, a),
            Self::HemiOct { blue_to_alpha } => {
                let x = (f32::from(r) + f32::from(g) - 256.0) / 255.0;
                let y = (f32::from(r) - f32::from(g)) / 255.0;
                let z = 1.0 - x.abs() - y.abs();
                let length = (x * x + y * y + z * z).sqrt();
                let [r, g, normal_z] = [x, y, z].map(|v| byte(127.5 * (1.0 + v / length)));
                [r, g, normal_z, if blue_to_alpha { b } else { a }]
            }
        }
    }
}

const MAX_PROCESSORS: usize = 4096;

#[derive(Default)]
struct Processors {
    ycocg: bool,
    normal: bool,
    hemi_oct: bool,
    hemi_roughness: bool,
    roughness_only: bool,
}

impl Processors {
    fn record(&mut self, name: &str) {
        match name {
            YCOCG => self.ycocg = true,
            NORMALS => self.normal = true,
            HEMI_OCT => self.hemi_oct = true,
            HEMI_OCT_ISO | HEMI_OCT_ANISO => self.hemi_roughness = true,
            ANISO_ROUGHNESS => self.roughness_only = true,
            _ => {}
        }
    }

    fn content(&self, format: PixelFormat) -> TextureContent {
        // A roughness-only derivative inherits processors from the normal that produced it.
        if !self.roughness_only && (self.hemi_oct || self.hemi_roughness) {
            return TextureContent::HemiOct {
                blue_to_alpha: self.hemi_roughness && format != PixelFormat::Bc5,
            };
        }
        if format == PixelFormat::Bc3 {
            if self.ycocg {
                return TextureContent::YCoCg;
            }
            if self.normal && !self.roughness_only {
                return TextureContent::Normal;
            }
        }
        TextureContent::Colour
    }

    fn read_legacy(&mut self, data: &[u8], budget: &mut Budget) -> Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        // Also accept the compact, text-only dependency list used by existing callers.
        if data.starts_with(b"Texture Compiler Version ") {
            if data.len() > super::MAX_NAME_BYTES {
                return Err(malformed("vtex", "oversized texture processor list"));
            }
            budget.charge(data.len())?;
            for bytes in data.split(|&b| b == 0) {
                let name = std::str::from_utf8(bytes)
                    .map_err(|_| malformed("vtex", "invalid processor name"))?;
                self.record(name);
            }
            return Ok(());
        }
        let mut c = Cursor::at(data, 24, "vtex edit info")?; // Fourth REDI table: special dependencies.
        let start = c.offset32()?;
        let count = c.u32()? as usize;
        if count == 0 {
            return Ok(());
        }
        if count > MAX_PROCESSORS || data.get(start..).is_none_or(|rest| count > rest.len() / 16) {
            return Err(malformed("vtex", "invalid special dependency table"));
        }
        budget.charge(count * 16)?;
        let mut c = Cursor::at(data, start, "vtex edit info")?;
        for _ in 0..count {
            let name = super::offset_string(data, c.pos(), c.i32()?, "vtex edit info")?;
            let compiler = super::offset_string(data, c.pos(), c.i32()?, "vtex edit info")?;
            c.take(8)?; // fingerprint and user data
            if compiler == "CompileTexture" {
                self.record(name);
            }
        }
        Ok(())
    }
}

fn byte(v: f32) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
}

/// Positive tangent-space Z for the two unsigned components stored in BC5.
pub(super) fn bc5_normal_z(r: u8, g: u8) -> u8 {
    let [x, y] = [r, g].map(|axis| 2.0 * (f32::from(axis) / 255.0) - 1.0);
    super::rgba::unorm8(0.5 + 0.5 * (1.0 - x * x - y * y).max(0.0).sqrt())
}

/// Scaled YCoCg-DXT5: luma in alpha, chroma in red and green around 128 divided by a scale kept
/// in blue's top five bits.
fn ycocg(r: u8, g: u8, b: u8, y: u8) -> [u8; 4] {
    let scale = f32::from((b >> 3) + 1);
    let co = (f32::from(r) - 128.0) / scale;
    let cg = (f32::from(g) - 128.0) / scale;
    let y = f32::from(y);
    [byte(y + co - cg), byte(y + cg), byte(y - co - cg), 255]
}

/// A DXT5nm normal: x in alpha, y in green, z from the unit length (none when the pair is
/// longer than one, as the blocks round), in whole numbers as Source2Viewer reconstructs it; the
/// unused red is kept in alpha, where its swap of red and alpha leaves it.
fn normal(r: u8, g: u8, a: u8) -> [u8; 4] {
    let x = 2 * i32::from(a) - 255;
    let y = 2 * i32::from(g) - 255;
    // A negative square makes NaN, which becomes 0.
    let z = ((255 * 255 - x * x - y * y) as f32).sqrt() as i32;
    let unit = |v: i32| (v / 2 + 128).clamp(0, 255) as u8;
    [unit(x), unit(y), unit(z), r]
}
