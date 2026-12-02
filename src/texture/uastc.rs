//! UASTC LDR 4×4 encoding for KHR_texture_basisu companion images.
//!
//! This encoder uses the single-subset RGB and dual-plane RGBA modes. The latter gives
//! opacity its own interpolation weights, independent of the color fit. Flat blocks
//! store their exact RGBA value. The wire layout follows the Basis Universal transcoder.

use super::ktx2::{self, Encoding};
use super::rgba;
use super::vtex::{Texture, rgba8_size};
use crate::error::Result;

type Rgba = [u8; 4];
type Block = [Rgba; 16];

pub(crate) fn encode(
    source: &Texture,
    encoding: Encoding,
    normal: bool,
    pack: impl Fn(&mut [u8]),
) -> Result<Vec<u8>> {
    // The glTF extension requires block-aligned base dimensions. Resample over the whole
    // image so the original UV range still covers it.
    let width = source.width().next_multiple_of(4);
    let height = source.height().next_multiple_of(4);
    rgba8_size(width, height)?;
    let count = width.max(height).ilog2() + 1;
    let mut mips = Vec::with_capacity(count as usize);
    let mut pixels = Vec::new();
    let mut alpha = false;
    let (mut w, mut h) = (width, height);
    for level in 0..count {
        let (next_w, next_h) = ((width >> level).max(1), (height >> level).max(1));
        pixels = if (level as usize) < source.mips().len() {
            let mut decoded = source.basisu_pixels(level as usize, normal)?;
            let source_size = (
                (source.width() >> level).max(1),
                (source.height() >> level).max(1),
            );
            if source_size != (next_w, next_h) {
                decoded = resize(&decoded, source_size, (next_w, next_h));
            }
            pack(&mut decoded);
            decoded
        } else {
            rgba::halve(&pixels, w, h, encoding == Encoding::Srgb)
        };
        (w, h) = (next_w, next_h);
        let (blocks, has_alpha) = encode_level(&pixels, w, h);
        mips.push(blocks);
        alpha |= has_alpha;
    }
    Ok(ktx2::write_uastc(width, height, encoding, alpha, &mips))
}

fn resize(pixels: &[u8], (w, h): (u32, u32), (width, height): (u32, u32)) -> Vec<u8> {
    let pixels = pixels.as_chunks::<4>().0;
    let mut out = Vec::with_capacity(width as usize * height as usize * 4);
    for y in 0..height {
        let row = (2 * y + 1) * h / (2 * height);
        for x in 0..width {
            let column = (2 * x + 1) * w / (2 * width);
            out.extend_from_slice(&pixels[(row * w + column) as usize]);
        }
    }
    out
}

fn encode_level(pixels: &[u8], width: u32, height: u32) -> (Vec<u8>, bool) {
    let pixels = pixels.as_chunks::<4>().0;
    let mut out = Vec::with_capacity((width.div_ceil(4) * height.div_ceil(4) * 16) as usize);
    let mut has_alpha = false;
    for y in (0..height).step_by(4) {
        for x in (0..width).step_by(4) {
            let block: Block = std::array::from_fn(|index| {
                let row = (y + index as u32 / 4).min(height - 1);
                let column = (x + index as u32 % 4).min(width - 1);
                pixels[(row * width + column) as usize]
            });
            let alpha = block.iter().any(|pixel| pixel[3] != 255);
            out.extend_from_slice(&encode_block(&block, alpha));
            has_alpha |= alpha;
        }
    }
    (out, has_alpha)
}

#[derive(Default)]
struct Bits {
    word: u128,
    length: u32,
}

impl Bits {
    fn push(&mut self, value: u8, width: u32) {
        debug_assert!(u128::from(value) < (1 << width) && self.length + width <= 128);
        self.word |= u128::from(value) << self.length;
        self.length += width;
    }
}

fn solid([r, g, b, a]: Rgba) -> [u8; 16] {
    let mut bits = Bits::default();
    bits.push(0x17, 5); // Mode 8.
    for channel in [r, g, b, a] {
        bits.push(channel, 8);
    }
    // A solid ETC1 fallback uses 5-bit base channels and the smallest positive modifier.
    bits.push(1, 1);
    bits.push(0, 3);
    bits.push(2, 2);
    for channel in [r, g, b] {
        bits.push(
            ((u16::from(channel.saturating_sub(2)) * 31 + 127) / 255) as u8,
            5,
        );
    }
    bits.word.to_le_bytes()
}

fn encode_block(block: &Block, has_alpha: bool) -> [u8; 16] {
    if block[1..].iter().all(|pixel| *pixel == block[0]) {
        return solid(block[0]);
    }
    let rgb = block.map(|[r, g, b, _]| [r, g, b]);
    let farthest = |from| {
        rgb.iter()
            .copied()
            .max_by_key(|&pixel| distance(pixel, from))
            .expect("a UASTC block has 16 texels")
    };
    let first = farthest(rgb[0]);
    let mut endpoints = [first, farthest(first)];
    let span = (0..3)
        .map(|c| endpoints[0][c].abs_diff(endpoints[1][c]))
        .max()
        .unwrap_or_default();
    // ETC1 transcoders can reuse one intensity table for both halves of the block.
    let intensity = [8, 17, 29, 42, 60, 80, 106, 183]
        .iter()
        .position(|&modifier| u16::from(span) <= 2 * modifier)
        .expect("the largest ETC1 table spans 255") as u8;

    let mut bits = Bits::default();
    if has_alpha {
        bits.push(0, 2); // Mode 11.
        bits.push(0, 3); // BC1 hint, ETC1 flip and differential mode.
        bits.push(intensity, 3);
        bits.push(intensity, 3);
        let alpha = block.map(|pixel| [pixel[3]]);
        let [min, max] = alpha
            .iter()
            .fold([255, 0], |[min, max], &[a]| [min.min(a), max.max(a)]);
        // EAC alpha table 0 spans 29 units. Its multiplier must be nonzero.
        bits.push((max - min).div_ceil(29).max(1) << 4, 8);
        bits.push(3, 2); // The second weight plane drives alpha.
        let mut alpha_endpoints = [[quantize48(min)], [quantize48(max)]];
        endpoints = endpoints.map(|rgb| rgb.map(quantize48));
        let weights = fit_weights(&rgb, &mut endpoints, unquantize48);
        let alpha_weights = fit_weights(&alpha, &mut alpha_endpoints, unquantize48);
        let [[r0, g0, b0], [r1, g1, b1]] = endpoints;
        let [[a0], [a1]] = alpha_endpoints;
        push_endpoints48(&mut bits, [r0, r1, g0, g1, b0, b1, a0, a1]);
        for (index, (rgb, alpha)) in weights.into_iter().zip(alpha_weights).enumerate() {
            let width = if index == 0 { 1 } else { 2 };
            bits.push(rgb, width);
            bits.push(alpha, width);
        }
        debug_assert_eq!(bits.length, 128);
    } else {
        bits.push(0x35, 6); // Mode 1.
        bits.push(0, 4); // Two BC1 hints, ETC1 flip and differential mode.
        bits.push(intensity, 3);
        bits.push(intensity, 3);
        bits.push(0, 5); // ETC1 endpoint bias.
        let weights = fit_weights(&rgb, &mut endpoints, |channel| channel);
        for (first, last) in endpoints[0].into_iter().zip(endpoints[1]) {
            bits.push(first, 8);
            bits.push(last, 8);
        }
        for (index, weight) in weights.into_iter().enumerate() {
            bits.push(weight, if index == 0 { 1 } else { 2 });
        }
    }
    bits.word.to_le_bytes()
}

fn distance<const N: usize>(left: [u8; N], right: [u8; N]) -> u32 {
    left.into_iter()
        .zip(right)
        .map(|(left, right)| u32::from(left.abs_diff(right)).pow(2))
        .sum()
}

fn fit_weights<const N: usize>(
    pixels: &[[u8; N]; 16],
    endpoints: &mut [[u8; N]; 2],
    decode: impl Fn(u8) -> u8,
) -> [u8; 16] {
    let [low, high] = endpoints.map(|endpoint| endpoint.map(&decode));
    let palette = [0, 21, 43, 64].map(|weight| {
        std::array::from_fn(|c| {
            let (low, high) = (u16::from(low[c]), u16::from(high[c]));
            (((64 - weight) * low + weight * high + 32) / 64) as u8
        })
    });
    let mut weights = pixels.map(|pixel| {
        palette
            .iter()
            .enumerate()
            .min_by_key(|&(_, &color)| distance(pixel, color))
            .expect("four interpolation weights")
            .0 as u8
    });
    // The anchor texel stores only one bit. A simultaneous endpoint swap and weight
    // reversal preserves the interpolated colors.
    if weights[0] >= 2 {
        endpoints.swap(0, 1);
        weights = weights.map(|weight| 3 - weight);
    }
    weights
}

// ASTC endpoint range 0–47 interleaves a four-bit field and a trit. The low bit
// complements the value, while the remaining binary bits and the trit span 0–127.
fn quantize48(value: u8) -> u8 {
    let complement = value >> 7;
    let half = if complement == 0 { value } else { !value };
    let index = ((u16::from(half) * 47 + 127) / 255) as u8;
    ((index / 3) * 2) | ((index % 3) << 4) | complement
}

fn unquantize48(code: u8) -> u8 {
    let repeated = u16::from((code >> 1) & 7);
    let value = (((repeated << 6) | repeated) + 22 * u16::from(code >> 4)) >> 2;
    if code & 1 == 0 {
        value as u8
    } else {
        !(value as u8)
    }
}

fn push_endpoints48(bits: &mut Bits, components: [u8; 8]) {
    // UASTC stores the trits as base-three integers in groups of five and three,
    // followed by the four ordinary bits of every component.
    let trits = |group: &[u8]| {
        group
            .iter()
            .rev()
            .fold(0, |value, component| 3 * value + (component >> 4))
    };
    bits.push(trits(&components[..5]), 8);
    bits.push(trits(&components[5..]), 5);
    for component in components {
        bits.push(component & 15, 4);
    }
}
