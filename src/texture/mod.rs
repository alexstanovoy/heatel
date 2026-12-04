//! Textures: Valve's `vtex_c` decoded to the pixel data they hold, and written as KTX2.

mod bc6;
mod convert;
mod eac;
mod format;
mod ktx2;
mod native;
mod rgba;
mod sheet;
pub(crate) mod uastc;
mod vtex;

pub use convert::TextureContent;
pub use format::{PixelFormat, VTexFormat};
pub use ktx2::{Encoding, to_plain as ktx2_to_plain};
pub use native::{
    EmbeddedImage, Rgba8Options, TextureFlags, TextureMeta, TextureMip, VTex, embedded_image,
};
pub use sheet::{Frame, FrameImage, Sequence, Sheet, VTexFrame, VTexSequence, VTexSheet};
pub use vtex::Texture;

const MAX_NAME_BYTES: usize = 4096;

/// A signed, field-relative UTF-8 string in a texture table. Zero denotes the empty name.
fn offset_string<'a>(
    data: &'a [u8],
    field: usize,
    delta: i32,
    what: &'static str,
) -> crate::Result<&'a str> {
    use crate::error::malformed;
    if delta == 0 {
        return Ok("");
    }
    let bytes = field
        .checked_add_signed(delta as isize)
        .and_then(|at| data.get(at..))
        .ok_or_else(|| malformed(what, "string offset outside block"))?;
    let end = bytes
        .iter()
        .take(MAX_NAME_BYTES + 1)
        .position(|&b| b == 0)
        .ok_or_else(|| malformed(what, "unterminated or oversized string"))?;
    std::str::from_utf8(&bytes[..end]).map_err(|_| malformed(what, "invalid UTF-8 string"))
}

/// What a material reads a texture as, which decides its encoding and the block format an image
/// made from it is compressed to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Role {
    /// Colours on the sRGB curve: base colour, emission.
    Colour,
    /// A tangent-space normal.
    Normal,
    /// Plain numbers: masks, occlusion, roughness, metalness.
    Data,
}

impl Role {
    /// How a texture of this role is encoded.
    pub fn encoding(self) -> Encoding {
        match self {
            Self::Colour => Encoding::Srgb,
            Self::Normal | Self::Data => Encoding::Linear,
        }
    }
}

#[cfg(all(test, any(unix, windows)))]
mod audit;

#[cfg(test)]
mod tests;
