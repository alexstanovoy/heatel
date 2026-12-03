use crate::error::{Result, malformed};

/// Gives an invalid computed number a stable representation.
pub(crate) fn canonicalize_nan(value: f32) -> f32 {
    if value.is_nan() {
        f32::from_bits(0x7fc0_0000)
    } else {
        value
    }
}

/// An IEEE 754 binary16 as `f32`, preserving the sign and all NaN payload bits.
pub(crate) fn half_to_f32(bits: u16) -> f32 {
    let sign = u32::from(bits >> 15) << 31;
    let exponent = u32::from(bits >> 10 & 0x1f);
    let mantissa = u32::from(bits & 0x3ff);
    let magnitude = match exponent {
        // Subnormal: mantissa × 2^-24, exactly representable in f32.
        0 => (mantissa as f32 * f32::from_bits(0x3380_0000)).to_bits(),
        0x1f => 0xff << 23 | mantissa << 13,
        e => (e + 112) << 23 | mantissa << 13,
    };
    f32::from_bits(sign | magnitude)
}

/// A bounds-checked little-endian reader over a byte slice; `what` names the format in errors.
#[derive(Clone, Debug)]
pub(crate) struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
    what: &'static str,
}

impl<'a> Cursor<'a> {
    pub(crate) fn new(data: &'a [u8], what: &'static str) -> Self {
        Self { data, pos: 0, what }
    }

    pub(crate) fn at(data: &'a [u8], pos: usize, what: &'static str) -> Result<Self> {
        let mut cursor = Self::new(data, what);
        cursor.take(pos)?;
        Ok(cursor)
    }

    pub(crate) fn pos(&self) -> usize {
        self.pos
    }

    pub(crate) fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }

    pub(crate) fn rest(&self) -> &'a [u8] {
        &self.data[self.pos..]
    }

    pub(crate) fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(len)
            .filter(|&end| end <= self.data.len())
            .ok_or_else(|| {
                malformed(
                    self.what,
                    format!(
                        "{len} bytes at {} run past the end ({})",
                        self.pos,
                        self.data.len()
                    ),
                )
            })?;
        let bytes = &self.data[self.pos..end];
        self.pos = end;
        Ok(bytes)
    }

    pub(crate) fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut out = [0; N];
        out.copy_from_slice(self.take(N)?);
        Ok(out)
    }

    pub(crate) fn u8(&mut self) -> Result<u8> {
        Ok(self.array::<1>()?[0])
    }

    pub(crate) fn u16(&mut self) -> Result<u16> {
        self.array().map(u16::from_le_bytes)
    }

    pub(crate) fn u32(&mut self) -> Result<u32> {
        self.array().map(u32::from_le_bytes)
    }

    pub(crate) fn i32(&mut self) -> Result<i32> {
        self.array().map(i32::from_le_bytes)
    }

    pub(crate) fn u64(&mut self) -> Result<u64> {
        self.array().map(u64::from_le_bytes)
    }

    pub(crate) fn f32(&mut self) -> Result<f32> {
        self.array().map(f32::from_le_bytes)
    }

    pub(crate) fn finite_f32(&mut self) -> Result<f32> {
        let value = self.f32()?;
        if !value.is_finite() {
            return Err(malformed(self.what, "non-finite number"));
        }
        Ok(value)
    }

    /// A `u32` offset counted from its own field: the position it points at (which a 32-bit
    /// target may not reach).
    pub(crate) fn offset32(&mut self) -> Result<usize> {
        let field = self.pos;
        let delta = self.u32()?;
        field
            .checked_add(delta as usize)
            .ok_or_else(|| malformed(self.what, format!("offset {delta} at {field} overflows")))
    }

    /// A signed `i32` offset counted from its own field.
    pub(crate) fn rel_offset32(&mut self) -> Result<usize> {
        self.rel_offset32_or_none()?
            .ok_or_else(|| malformed(self.what, "relative offset overflow"))
    }

    /// Reads a signed relative offset, returning `None` if its target cannot fit a `usize`.
    pub(crate) fn rel_offset32_or_none(&mut self) -> Result<Option<usize>> {
        let field = self.pos;
        let delta = self.i32()?;
        Ok(field.checked_add_signed(delta as isize))
    }

    /// A count or size field that must not be negative.
    pub(crate) fn len32(&mut self) -> Result<usize> {
        let value = self.i32()?;
        usize::try_from(value).map_err(|_| malformed(self.what, format!("negative size {value}")))
    }

    /// The bytes up to the next NUL; the NUL is consumed, not returned.
    pub(crate) fn cstr(&mut self) -> Result<&'a [u8]> {
        let rest = self.rest();
        let len = rest
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(|| malformed(self.what, format!("unterminated string at {}", self.pos)))?;
        self.pos += len + 1;
        Ok(&rest[..len])
    }

    pub(crate) fn align(&mut self, to: usize) -> Result<()> {
        let pad = self.pos.next_multiple_of(to) - self.pos;
        self.take(pad).map(drop)
    }
}
