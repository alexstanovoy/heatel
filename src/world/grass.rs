//! Procedural grass (`.vgrass`, version 2), which a world node names in `m_grassFileName`: the
//! four card materials its grass draws and, for each world layer, its tiles. A tile is a square
//! of [`GRASS_TILE_SIZE`] units sampled at [`GRASS_GRID`]×[`GRASS_GRID`] points from edge to edge;
//! at each point it holds the ground height, one density per card material, a skew direction
//! with a brightness, and a tint.
//!
//! Layout: `u32` version, `u32` tile count of the file, `u32` unused; four NUL-padded
//! 260-byte material paths; then each layer to the end of the file: its NUL-terminated name in
//! 260 bytes (the bytes after the NUL are left over from the tools and mean nothing), `u32` tile
//! count and its tiles. A tile: a row-major 3×4 transform as 12 `f32`, `u32` 256 (its point count), `u32` unused,
//! the heights as 256 binary16 values, the densities as a BC3 16×16 image (one channel per
//! material), the skews and brightnesses as 256 RGB8 values and the tints as a BC1 16×16 image.
//! Points run in rows of increasing tile Y, each row in increasing tile X.

use crate::budget::Budget;
use crate::bytes::{Cursor, half_to_f32};
use crate::error::{Result, malformed};
use crate::texture::{PixelFormat, decode_rgba8};

const WHAT: &str = "vgrass";
const VERSION: u32 = 2;
const NAME_BYTES: usize = 260;
const DENSITY_BYTES: usize = 256;
const SKEW_BYTES: usize = GRASS_POINTS * 3;
const TINT_BYTES: usize = 128;
/// The bytes of one tile: its transform, the two size fields and the four point images.
const TILE_BYTES: usize = 48 + 8 + GRASS_POINTS * 2 + DENSITY_BYTES + SKEW_BYTES + TINT_BYTES;

/// Card materials of one grass file; a tile's density channel `i` is the density of material `i`.
pub const GRASS_MATERIALS: usize = 4;
/// Points along each side of a tile.
pub const GRASS_GRID: usize = 16;
/// Points of a tile.
pub const GRASS_POINTS: usize = GRASS_GRID * GRASS_GRID;
/// The side of a tile in world units; its transform places the tile's centre.
pub const GRASS_TILE_SIZE: f32 = 256.0;

/// A `.vgrass` file.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct GrassFile {
    /// The card material of each density channel (`.vmat` paths), `None` for an empty slot.
    pub materials: [Option<String>; GRASS_MATERIALS],
    /// The layers in file order.
    pub layers: Vec<GrassLayer>,
}

/// The tiles of one world layer.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct GrassLayer {
    /// The world layer (`world_layer_radiant_base`, ...); empty for the map's base world.
    pub name: String,
    /// Its tiles in file order.
    pub tiles: Vec<GrassTile>,
}

/// One tile; every array is indexed by point, `y * GRASS_GRID + x`.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct GrassTile {
    /// Row-major 3×4 transform from tile space, where X and Y run from `-128` to `128` and Z is
    /// [`GrassTile::height`], to the world.
    pub transform: [[f32; 4]; 3],
    /// The ground height in tile space.
    pub height: [f32; GRASS_POINTS],
    /// The density of each card material, `0..=255` for none to full.
    pub density: [[u8; 4]; GRASS_POINTS],
    /// The skew direction as two unsigned-normalized signed components (`2 v / 255 - 1`) in tile
    /// space, then the brightness.
    pub skew_brightness: [[u8; 3]; GRASS_POINTS],
    /// The tint, plain (not sRGB-encoded) RGB.
    pub tint: [[u8; 3]; GRASS_POINTS],
}

impl GrassFile {
    /// Reads a `.vgrass` file, charging what it keeps to `budget`.
    ///
    /// # Errors
    ///
    /// When the version is not 2, a field is out of range, the layers' tiles do not add up to
    /// the file's count, the file ends inside a record or continues past its last tile, or the
    /// tiles take more than `budget` has left.
    pub fn read(bytes: &[u8], budget: &mut Budget) -> Result<Self> {
        let mut cursor = Cursor::new(bytes, WHAT);
        let version = cursor.u32()?;
        if version != VERSION {
            return Err(malformed(
                WHAT,
                format!("version {version}, only {VERSION} is read"),
            ));
        }
        let total = cursor.u32()? as usize;
        cursor.u32()?;
        let mut materials: [Option<String>; GRASS_MATERIALS] = Default::default();
        for slot in &mut materials {
            let name = name(cursor.take(NAME_BYTES)?, budget)?;
            *slot = (!name.is_empty()).then_some(name);
        }
        let mut layers = Vec::new();
        let mut read = 0usize;
        while cursor.remaining() > 0 {
            let name = name(cursor.take(NAME_BYTES)?, budget)?;
            let count = cursor.u32()? as usize;
            read = read
                .checked_add(count)
                .filter(|&read| read <= total)
                .ok_or_else(|| {
                    malformed(WHAT, format!("layer {name:?} runs past {total} tiles"))
                })?;
            if count
                .checked_mul(TILE_BYTES)
                .is_none_or(|n| n > cursor.remaining())
            {
                return Err(malformed(
                    WHAT,
                    format!(
                        "layer {name:?} has {count} tiles, {} bytes are left",
                        cursor.remaining()
                    ),
                ));
            }
            budget.slots::<GrassLayer>(1)?;
            budget.slots::<GrassTile>(count)?;
            let tiles = (0..count)
                .map(|_| tile(&mut cursor))
                .collect::<Result<_>>()?;
            layers.push(GrassLayer { name, tiles });
        }
        if read != total {
            return Err(malformed(
                WHAT,
                format!("the layers hold {read} tiles, the file says {total}"),
            ));
        }
        Ok(Self { materials, layers })
    }
}

/// A NUL-terminated name in a fixed field.
fn name(field: &[u8], budget: &mut Budget) -> Result<String> {
    let end = field
        .iter()
        .position(|&b| b == 0)
        .ok_or_else(|| malformed(WHAT, "a name fills its field without a NUL"))?;
    let text =
        std::str::from_utf8(&field[..end]).map_err(|_| malformed(WHAT, "a name is not UTF-8"))?;
    budget.copy(&text.replace('\\', "/"))
}

fn tile(cursor: &mut Cursor<'_>) -> Result<GrassTile> {
    let mut transform = [[0.0; 4]; 3];
    for value in transform.as_flattened_mut() {
        *value = cursor.finite_f32()?;
    }
    let points = cursor.u32()?;
    if points as usize != GRASS_POINTS {
        return Err(malformed(
            WHAT,
            format!("a tile of {points} points, expected {GRASS_POINTS}"),
        ));
    }
    cursor.u32()?;
    let mut height = [0.0; GRASS_POINTS];
    for value in &mut height {
        *value = half_to_f32(cursor.u16()?);
        if !value.is_finite() {
            return Err(malformed(WHAT, "a tile height is not finite"));
        }
    }
    let grid = GRASS_GRID as u32;
    let density_rgba = decode_rgba8(PixelFormat::Bc3, cursor.take(DENSITY_BYTES)?, grid, grid)?;
    let skew = cursor.take(SKEW_BYTES)?;
    let tint_rgba = decode_rgba8(PixelFormat::Bc1, cursor.take(TINT_BYTES)?, grid, grid)?;
    let mut density = [[0; 4]; GRASS_POINTS];
    for (out, pixel) in density.iter_mut().zip(density_rgba.as_chunks::<4>().0) {
        *out = *pixel;
    }
    let mut skew_brightness = [[0; 3]; GRASS_POINTS];
    for (out, value) in skew_brightness.iter_mut().zip(skew.as_chunks::<3>().0) {
        *out = *value;
    }
    let mut tint = [[0; 3]; GRASS_POINTS];
    for (out, pixel) in tint.iter_mut().zip(tint_rgba.as_chunks::<4>().0) {
        *out = [pixel[0], pixel[1], pixel[2]];
    }
    Ok(GrassTile {
        transform,
        height,
        density,
        skew_brightness,
        tint,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One grass file of one layer and one tile; every point has height 8, full density of the
    /// first material only, no skew at brightness 200, and BC1 colour 0 (white).
    fn file(version: u32, total: u32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend(version.to_le_bytes());
        out.extend(total.to_le_bytes());
        out.extend(0u32.to_le_bytes());
        for slot in 0..GRASS_MATERIALS {
            let mut field = [0u8; NAME_BYTES];
            if slot == 0 {
                field[..14].copy_from_slice(b"materials\\a.vm");
            }
            out.extend(field);
        }
        let mut layer = [0xaau8; NAME_BYTES];
        layer[..6].copy_from_slice(b"layer\0");
        out.extend(layer);
        out.extend(1u32.to_le_bytes());
        for value in [
            1.0f32, 0.0, 0.0, 128.0, 0.0, 1.0, 0.0, -128.0, 0.0, 0.0, 1.0, 4.0,
        ] {
            out.extend(value.to_le_bytes());
        }
        out.extend((GRASS_POINTS as u32).to_le_bytes());
        out.extend(1280u32.to_le_bytes());
        for _ in 0..GRASS_POINTS {
            out.extend(0x4800u16.to_le_bytes());
        }
        // BC3: alpha 0 everywhere; colour endpoints red 31 and black, every index 0.
        for _ in 0..16 {
            out.extend([0, 0, 0, 0, 0, 0, 0, 0, 0x00, 0xf8, 0, 0, 0, 0, 0, 0]);
        }
        for _ in 0..GRASS_POINTS {
            out.extend([127, 127, 200]);
        }
        for _ in 0..16 {
            out.extend([0xff, 0xff, 0, 0, 0, 0, 0, 0]);
        }
        out
    }

    #[test]
    fn a_tile_reads_its_transform_and_every_point_image() {
        let grass = GrassFile::read(&file(2, 1), &mut Budget::default()).unwrap();
        assert_eq!(
            grass.materials,
            [Some("materials/a.vm".to_owned()), None, None, None]
        );
        assert_eq!(grass.layers.len(), 1);
        assert_eq!(grass.layers[0].name, "layer");
        let tile = &grass.layers[0].tiles[0];
        assert_eq!(tile.transform[0], [1.0, 0.0, 0.0, 128.0]);
        assert_eq!(tile.transform[2], [0.0, 0.0, 1.0, 4.0]);
        assert!(tile.height.iter().all(|&h| h == 8.0));
        assert!(tile.density.iter().all(|&d| d == [255, 0, 0, 0]));
        assert!(tile.skew_brightness.iter().all(|&s| s == [127, 127, 200]));
        assert!(tile.tint.iter().all(|&t| t == [255, 255, 255]));
    }

    #[test]
    fn another_version_is_refused_by_number() {
        let error = GrassFile::read(&file(3, 1), &mut Budget::default()).unwrap_err();
        assert_eq!(error.to_string(), "vgrass: version 3, only 2 is read");
    }

    #[test]
    fn layers_that_do_not_add_up_to_the_file_count_are_refused() {
        let error = GrassFile::read(&file(2, 2), &mut Budget::default()).unwrap_err();
        assert_eq!(
            error.to_string(),
            "vgrass: the layers hold 1 tiles, the file says 2"
        );
        let error = GrassFile::read(&file(2, 0), &mut Budget::default()).unwrap_err();
        assert_eq!(
            error.to_string(),
            "vgrass: layer \"layer\" runs past 0 tiles"
        );
    }

    #[test]
    fn a_layer_longer_than_the_file_is_refused_before_reading_tiles() {
        let mut bytes = file(2, 1);
        bytes.truncate(bytes.len() - 1);
        let error = GrassFile::read(&bytes, &mut Budget::default()).unwrap_err();
        assert!(
            error
                .to_string()
                .starts_with("vgrass: layer \"layer\" has 1 tiles, "),
            "{error}"
        );
    }
}
