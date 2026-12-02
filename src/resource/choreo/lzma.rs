//! Raw LZMA1 with a known output size. Source's wrapper supplies the five properties
//! bytes separately. The output itself supplies the dictionary for backward matches.

use crate::Budget;
use crate::bytes::Cursor;
use crate::error::{Result, malformed};

pub(super) const MAX_SCENE: usize = 16 << 20;
const MAX_DICTIONARY: usize = 64 << 20;
const WHAT: &str = "choreography LZMA";

// The probability models have fixed sizes except for the literal contexts.
const IS_MATCH: usize = 0;
const IS_REP: usize = IS_MATCH + 12 * 16;
const REP_G0: usize = IS_REP + 12;
const REP_G1: usize = REP_G0 + 12;
const REP_G2: usize = REP_G1 + 12;
const SHORT_REP: usize = REP_G2 + 12;
const POS_SLOT: usize = SHORT_REP + 12 * 16;
const DISTANCE: usize = POS_SLOT + 4 * 64;
const ALIGN: usize = DISTANCE + 114;
const LENGTH: usize = ALIGN + 16;
const REP_LENGTH: usize = LENGTH + 2 + 16 * 16 + 256;
const LITERAL: usize = REP_LENGTH + 2 + 16 * 16 + 256;

struct Decoder<'a> {
    input: Cursor<'a>,
    range: u32,
    code: u32,
    probabilities: Vec<u16>,
}

impl<'a> Decoder<'a> {
    fn new(input: &'a [u8], count: usize, budget: &mut Budget) -> Result<Self> {
        let mut input = Cursor::new(input, WHAT);
        if input.u8()? != 0 {
            return Err(malformed(WHAT, "range coder prefix"));
        }
        let code = u32::from_be_bytes(input.array()?);
        if code == u32::MAX {
            return Err(malformed(WHAT, "initial range code"));
        }
        budget.slots::<u16>(count)?;
        Ok(Self {
            input,
            range: u32::MAX,
            code,
            probabilities: vec![1024; count],
        })
    }

    fn normalize(&mut self) -> Result<()> {
        if self.range < (1 << 24) {
            self.range <<= 8;
            self.code = (self.code << 8) | u32::from(self.input.u8()?);
        }
        Ok(())
    }

    fn bit(&mut self, index: usize) -> Result<usize> {
        let probability = &mut self.probabilities[index];
        let cut = (self.range >> 11) * u32::from(*probability);
        let one = self.code >= cut;
        if one {
            self.range -= cut;
            self.code -= cut;
            *probability -= *probability >> 5;
        } else {
            self.range = cut;
            *probability += (2048 - *probability) >> 5;
        }
        self.normalize()?;
        Ok(usize::from(one))
    }

    fn tree(&mut self, model: usize, bits: usize) -> Result<u32> {
        let mut node = 1;
        for _ in 0..bits {
            node = node * 2 + self.bit(model + node)?;
        }
        Ok((node - (1 << bits)) as u32)
    }

    fn reversed(&mut self, model: usize, bits: u32) -> Result<u32> {
        let mut node = 1;
        let mut value = 0;
        for place in 0..bits {
            let bit = self.bit(model + node)?;
            node = node * 2 + bit;
            value |= (bit as u32) << place;
        }
        Ok(value)
    }

    fn length(&mut self, base: usize, pos_state: usize) -> Result<u32> {
        if self.bit(base)? == 0 {
            return self.tree(base + 2 + 8 * pos_state, 3);
        }
        if self.bit(base + 1)? == 0 {
            return Ok(8 + self.tree(base + 130 + 8 * pos_state, 3)?);
        }
        Ok(16 + self.tree(base + 258, 8)?)
    }

    fn distance(&mut self, length_code: u32) -> Result<u32> {
        let slot = self.tree(POS_SLOT + 64 * length_code.min(3) as usize, 6)?;
        if slot < 4 {
            return Ok(slot);
        }
        let bits = (slot >> 1) - 1;
        let base = (2 | (slot & 1)) << bits;
        if slot < 14 {
            let model = DISTANCE + base as usize - slot as usize - 1;
            return Ok(base + self.reversed(model, bits)?);
        }
        let mut direct = 0;
        for _ in 0..bits - 4 {
            self.range >>= 1;
            let bit = self.code >= self.range;
            if bit {
                self.code -= self.range;
            }
            if self.code >= self.range {
                return Err(malformed(WHAT, "direct bit range"));
            }
            direct = (direct << 1) | u32::from(bit);
            self.normalize()?;
        }
        Ok(base + (direct << 4) + self.reversed(ALIGN, 4)?)
    }

    fn literal(&mut self, context: usize, predicted: Option<u8>) -> Result<u8> {
        let base = LITERAL + 768 * context;
        let mut node = 1;
        let mut prediction = predicted;
        for shift in (0..8).rev() {
            let expected = prediction.map(|byte| usize::from((byte >> shift) & 1));
            let model = base + node + expected.map_or(0, |bit| (1 + bit) * 256);
            let bit = self.bit(model)?;
            if expected != Some(bit) {
                prediction = None;
            }
            node = node * 2 + bit;
        }
        Ok(node as u8)
    }
}

struct History {
    state: usize,
    // The four most recent distances, with distance one represented by zero.
    recent: [u32; 4],
}

impl History {
    fn match_length(&mut self, d: &mut Decoder, pos: usize, state_index: usize) -> Result<usize> {
        let literal_state = self.state < 7;
        if d.bit(IS_REP + self.state)? == 0 {
            let len = d.length(LENGTH, pos)?;
            self.recent.rotate_right(1);
            self.recent[0] = d.distance(len)?;
            self.state = if literal_state { 7 } else { 10 };
            return Ok(len as usize + 2);
        }
        if d.bit(REP_G0 + self.state)? == 0 {
            if d.bit(SHORT_REP + state_index)? == 0 {
                self.state = if literal_state { 9 } else { 11 };
                return Ok(1);
            }
        } else {
            let index = if d.bit(REP_G1 + self.state)? == 0 {
                1
            } else if d.bit(REP_G2 + self.state)? == 0 {
                2
            } else {
                3
            };
            self.recent[..=index].rotate_right(1);
        }
        self.state = if literal_state { 8 } else { 11 };
        Ok(2 + d.length(REP_LENGTH, pos)? as usize)
    }
}

pub(super) fn decode(input: &[u8], output_len: usize, budget: &mut Budget) -> Result<Vec<u8>> {
    let mut c = Cursor::new(input, WHAT);
    let prop = usize::from(c.u8()?);
    let dictionary = (c.u32()? as usize).max(4096);
    if prop >= 225
        || dictionary > MAX_DICTIONARY
        || output_len > MAX_SCENE
        || input.len() > MAX_SCENE
    {
        return Err(malformed(
            WHAT,
            "properties, dictionary or scene size exceeds limit",
        ));
    }
    let lc = prop % 9;
    let lp = prop / 9 % 5;
    let pb = prop / 45;
    let mut d = Decoder::new(c.rest(), LITERAL + (768 << (lc + lp)), budget)?;
    budget.charge(output_len)?;
    let mut output = Vec::with_capacity(output_len);
    let mut history = History {
        state: 0,
        recent: [0; 4],
    };
    loop {
        // Known-size streams can finish without an end marker. When there are remaining
        // range bytes, consume the marker as one final symbol.
        let finished = output.len() == output_len;
        if finished && d.input.remaining() == 0 && d.code == 0 {
            return Ok(output);
        }
        let pos = output.len() & ((1 << pb) - 1);
        let state_index = history.state * 16 + pos;
        if d.bit(IS_MATCH + state_index)? == 0 {
            if finished {
                return Err(malformed(WHAT, "literal past declared output"));
            }
            let last = output.last().copied().unwrap_or(0u8);
            let context =
                ((output.len() & ((1 << lp) - 1)) << lc) + (usize::from(last) >> (8 - lc));
            let predicted = if history.state < 7 {
                None
            } else {
                // The last match validated its distance and left at least one output byte.
                Some(output[output.len() - 1 - history.recent[0] as usize])
            };
            output.push(d.literal(context, predicted)?);
            history.state = match history.state {
                0..=3 => 0,
                4..=9 => history.state - 3,
                _ => history.state - 6,
            };
            continue;
        }
        let length = history.match_length(&mut d, pos, state_index)?;
        let dist = history.recent[0];
        if dist == u32::MAX && finished && length == 2 && d.input.remaining() == 0 && d.code == 0 {
            return Ok(output);
        }
        if dist as usize >= dictionary
            || dist as usize >= output.len()
            || length > output_len - output.len()
        {
            return Err(malformed(
                WHAT,
                "match outside dictionary or declared output",
            ));
        }
        let distance = dist as usize + 1;
        for _ in 0..length {
            output.push(output[output.len() - distance]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // An independently encoded raw LZMA1 stream with overlapping matches and an end marker.
    const STREAM: &[u8] = &[
        93, 0, 16, 0, 0, 0, 52, 25, 72, 73, 200, 112, 134, 5, 154, 202, 205, 27, 183, 170, 223, 84,
        221, 165, 243, 95, 6, 230, 112, 124, 59, 251, 226, 97, 205, 211, 239, 19, 215, 4, 130, 185,
        75, 205, 80, 227, 134, 110, 214, 123, 203, 122, 139, 159, 170, 14, 75, 58, 31, 31, 228, 64,
        168, 202, 247, 193, 146, 128, 32, 41, 171, 128, 52, 167, 90, 210, 238, 182, 137, 186, 95,
        77, 87, 110, 90, 178, 78, 39, 244, 217, 158, 131, 130, 116, 220, 215, 182, 35, 160, 178,
        177, 155, 177, 22, 66, 63, 255, 254, 218, 218, 0,
    ];

    #[test]
    fn literals_matches_and_end_marker_round_trip() {
        let mut expected = b"heatel-wave-four raw lzma! ".repeat(16);
        expected.extend(0..64);
        expected.extend(b"heatel-wave-four raw lzma! ".repeat(12));
        assert_eq!(
            decode(STREAM, expected.len(), &mut Budget::default()).unwrap(),
            expected
        );
        for end in 0..STREAM.len() {
            assert!(
                decode(&STREAM[..end], expected.len(), &mut Budget::default()).is_err(),
                "cut at {end}"
            );
        }
        for length in [expected.len() - 1, expected.len() + 1, MAX_SCENE + 1] {
            assert!(decode(STREAM, length, &mut Budget::default()).is_err());
        }
    }

    #[test]
    fn nondefault_contexts_respect_the_advertised_dictionary() {
        // The two ramps are separated by more than the 4 KiB minimum dictionary.
        let mut stream = [
            63, 0, 32, 0, 0, 0, 0, 0, 64, 65, 49, 52, 143, 201, 220, 134, 218, 62, 16, 150, 111,
            217, 198, 167, 222, 85, 194, 122, 189, 25, 34, 8, 110, 66, 185, 233, 64, 46, 226, 51,
            68, 255, 128, 51, 237, 250, 177, 227, 78, 145, 16, 186, 220, 121, 153, 141, 228, 103,
            118, 165, 99, 155, 155, 219, 11, 7, 34, 170, 17, 193, 121, 218, 105, 143, 178, 172,
            193, 28, 109, 164, 160, 189, 5, 109, 6, 11, 96, 38, 251, 255, 254, 64, 59, 32,
        ];
        let mut expected = (0..48).collect::<Vec<u8>>();
        expected.extend([255; 5000]);
        expected.extend(0..48);
        assert_eq!(
            decode(&stream, expected.len(), &mut Budget::default()).unwrap(),
            expected
        );
        stream[1..5].copy_from_slice(&4096u32.to_le_bytes());
        assert!(decode(&stream, expected.len(), &mut Budget::default()).is_err());
    }

    #[test]
    fn lzma_rejects_bad_properties_and_tiny_caller_budgets() {
        let mut bad = STREAM.to_vec();
        bad[0] = 225;
        assert!(decode(&bad, 1, &mut Budget::default()).is_err());
        bad[0] = 93;
        bad[1..5].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode(&bad, 1, &mut Budget::default()).is_err());
        assert!(decode(STREAM, 800, &mut Budget::new(128)).is_err());
    }
}
