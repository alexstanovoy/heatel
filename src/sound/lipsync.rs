//! The lip sync a voice line carries in its `vsnd_c`, as Valve's sound compiler bakes it in:
//! its sentence (the phonemes heard, each over its stretch of time, and the emphasis curve)
//! and, in newer files, a morph animation (facial flex controller curves, named by the hash of
//! the controller's name). A renderer can move a speaking face by them (see [`crate::face`]).

use crate::budget::Budget;
use crate::bytes::Cursor;
use crate::error::{Result, malformed};
use crate::kv3::Value;
use crate::resource::Resource;

const WHAT: &str = "vsnd lip sync";
/// Most phonemes, emphasis samples, keys and channels a line may have; the longest of the
/// install's voice lines has a few hundred phonemes and its morph curves ~300 keys of 9.
const MAX_PHONEMES: usize = 1 << 13;
const MAX_KEYS: usize = 1 << 14;
const MAX_CHANNELS: usize = 256;

/// One phoneme heard: from `start` to `end` seconds into the line, its code (the IPA symbol's
/// code point, as Valve's phoneme tables key them).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Phoneme {
    /// Seconds into the line it starts at.
    pub start: f32,
    /// Seconds into the line it ends at.
    pub end: f32,
    /// The phoneme: its IPA symbol's code point.
    pub code: u32,
}

/// Flex controller curves over the line: per key time a value of each channel, normalized to
/// its controller's range (0 is its minimum, 1 its maximum).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MorphCurves {
    /// Per channel, the controller's name hashed as Source 2 hashes string tokens (MurmurHash2
    /// of the lower-cased name, seed `0x31415926`).
    pub names: Vec<u32>,
    /// Seconds into the line, increasing.
    pub times: Vec<f32>,
    /// Per key, one value per channel.
    pub values: Vec<Vec<f32>>,
    /// Seconds over which the curves weigh in at their start and out at their end.
    pub ease_in: f32,
    /// See [`ease_in`](Self::ease_in).
    pub ease_out: f32,
}

/// What a line's face does while it is spoken.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lipsync {
    /// The phonemes heard, in time order.
    pub phonemes: Vec<Phoneme>,
    /// The emphasis curve: seconds and intensity (0.5 is plain speech).
    pub emphasis: Vec<(f32, f32)>,
    /// The line's baked controller curves, in newer files.
    pub morph: Option<MorphCurves>,
}

impl Lipsync {
    /// The lip sync of a `vsnd_c`: none for a sound without (an effect, or a line compiled
    /// without its phonemes).
    ///
    /// # Errors
    ///
    /// A resource that does not read, a phoneme or key without its numbers, numbers that are
    /// not finite or out of time order, morph keys of the wrong width, and more than 8192
    /// phonemes, 16384 keys or 256 channels; and what passes `budget`. The `CTRL` block is
    /// decoded within it; the lip sync's lists copy numbers of the decoded values, each smaller
    /// than the value it charged, so what decoding took is charged again before they are built.
    /// The older layout's tables are charged by the bytes of the block they are read from.
    pub fn parse(bytes: &[u8], budget: &mut Budget) -> Result<Self> {
        let resource = Resource::parse(bytes)?;
        let before = budget.spent();
        match resource.kv3_in(b"CTRL", budget) {
            Some(ctrl) => {
                let ctrl = ctrl?;
                budget.charge(budget.spent() - before)?;
                match ctrl.root.get("m_vSound") {
                    Some(sound) => Self::from_ctrl(sound),
                    None => Ok(Self::default()),
                }
            }
            None => match resource.block(b"DATA") {
                Some(data) => {
                    budget.charge(data.len())?;
                    Self::from_data(data)
                }
                None => Ok(Self::default()),
            },
        }
    }

    /// Whether the line carries no lip sync at all.
    pub fn is_empty(&self) -> bool {
        self.phonemes.is_empty() && self.emphasis.is_empty() && self.morph.is_none()
    }

    /// The newer layout: `CTRL.m_vSound.m_Sentences`, the first sentence (a voice line has one).
    fn from_ctrl(sound: &Value) -> Result<Self> {
        let Some(sentence) = sound.array("m_Sentences").first() else {
            return Ok(Self::default());
        };
        let float = |v: &Value, key: &str| v.get(key).and_then(Value::as_f64).map(|f| f as f32);
        let phonemes = bounded(
            sentence.array("m_RunTimePhonemes"),
            MAX_PHONEMES,
            "phonemes",
        )?
        .iter()
        .map(|p| {
            let code = p.get("m_nPhonemeCode").and_then(Value::as_u64);
            match (float(p, "m_flStartTime"), float(p, "m_flEndTime"), code) {
                (Some(start), Some(end), Some(code)) => Ok(Phoneme {
                    start,
                    end,
                    code: u32::try_from(code).map_err(|_| malformed(WHAT, "phoneme code"))?,
                }),
                _ => Err(malformed(WHAT, "a phoneme without its times or code")),
            }
        })
        .collect::<Result<Vec<_>>>()?;
        let emphasis = bounded(
            sentence.array("m_EmphasisSamples"),
            MAX_KEYS,
            "emphasis samples",
        )?
        .iter()
        .map(|s| {
            let time = float(s, "time").or_else(|| float(s, "m_flTime"));
            let value = float(s, "value").or_else(|| float(s, "m_flValue"));
            time.zip(value)
                .ok_or_else(|| malformed(WHAT, "an emphasis sample without time or value"))
        })
        .collect::<Result<Vec<_>>>()?;
        let morph = match sentence.get("m_morphData") {
            Some(data) if data.as_object().is_some() => MorphCurves::from_kv3(data)?,
            _ => None,
        };
        Self {
            phonemes,
            emphasis,
            morph,
        }
        .checked()
    }

    /// The older binary layout: at byte 16 of `DATA` a `u32` offset (from its own field, 0 for
    /// none) to the sentence: a voice-duck flag (`u32`), then the phonemes and the emphasis
    /// samples, each an offset (from its own field) and a count. A phoneme is its start and end
    /// (`f32`) and its code (`u16`) followed by two padding bytes. An emphasis sample
    /// stores its time and value (`f32`).
    fn from_data(data: &[u8]) -> Result<Self> {
        let mut c = Cursor::new(data, WHAT);
        c.take(16)?;
        if c.remaining() < 4 {
            return Ok(Self::default());
        }
        let at = c.pos();
        let delta = c.u32()?;
        if delta == 0 {
            return Ok(Self::default());
        }
        let sentence = at
            .checked_add(delta as usize)
            .ok_or_else(|| malformed(WHAT, "sentence offset"))?;
        let mut c = Cursor::at(data, sentence, WHAT)?;
        c.u32()?;
        let phonemes = table(data, &mut c, 12, MAX_PHONEMES, |r| {
            let phoneme = Phoneme {
                start: r.f32()?,
                end: r.f32()?,
                code: u32::from(r.u16()?),
            };
            r.take(2)?;
            Ok(phoneme)
        })?;
        let emphasis = table(data, &mut c, 8, MAX_KEYS, |r| Ok((r.f32()?, r.f32()?)))?;
        Self {
            phonemes,
            emphasis,
            morph: None,
        }
        .checked()
    }

    /// Itself when every number is finite and every stretch runs forwards.
    fn checked(self) -> Result<Self> {
        let finite = self
            .phonemes
            .iter()
            .all(|p| p.start.is_finite() && p.end.is_finite() && p.start <= p.end)
            && self
                .emphasis
                .iter()
                .all(|(t, v)| t.is_finite() && v.is_finite());
        if !finite {
            return Err(malformed(
                WHAT,
                "a phoneme or sample out of order or not finite",
            ));
        }
        Ok(self)
    }
}

impl MorphCurves {
    /// `m_morphData`: `m_times`, the channels' `m_nameHashCodes` (or their `m_nameStrings`,
    /// hashed here), `m_samples` (a row per time) and the ease times. None when it has no keys.
    fn from_kv3(data: &Value) -> Result<Option<Self>> {
        let times = bounded(data.array("m_times"), MAX_KEYS, "morph keys")?
            .iter()
            .map(|t| t.as_f64().map(|t| t as f32))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| malformed(WHAT, "a morph key time that is no number"))?;
        let hashes = data.array("m_nameHashCodes");
        let names: Vec<u32> = if hashes.is_empty() {
            bounded(data.array("m_nameStrings"), MAX_CHANNELS, "morph channels")?
                .iter()
                .map(|n| n.as_str().map(token))
                .collect::<Option<_>>()
        } else {
            bounded(hashes, MAX_CHANNELS, "morph channels")?
                .iter()
                .map(|h| h.as_u64().and_then(|h| u32::try_from(h).ok()))
                .collect::<Option<_>>()
        }
        .ok_or_else(|| malformed(WHAT, "a morph channel's name"))?;
        let rows = data.array("m_samples");
        if rows.len() != times.len() {
            return Err(malformed(WHAT, "morph samples and times differ in number"));
        }
        let mut values = Vec::with_capacity(rows.len());
        for row in rows {
            let row: Vec<f32> = row
                .slice()
                .iter()
                .map(Value::finite_f32)
                .collect::<Option<_>>()
                .ok_or_else(|| malformed(WHAT, "a morph sample that is no number"))?;
            if row.len() != names.len() {
                return Err(malformed(WHAT, "a morph key of the wrong width"));
            }
            values.push(row);
        }
        let ordered = times.iter().all(|t| t.is_finite()) && times.windows(2).all(|w| w[0] <= w[1]);
        if !ordered {
            return Err(malformed(WHAT, "morph key times out of order"));
        }
        let ease = |key: &str| data.f32_field(key).map_or(0.0, |e| e.clamp(0.0, 60.0));
        Ok((!times.is_empty() && !names.is_empty()).then(|| Self {
            names,
            times,
            values,
            ease_in: ease("m_flEaseIn"),
            ease_out: ease("m_flEaseOut"),
        }))
    }
}

/// Source 2's string token of `name`: MurmurHash2 of its UTF-8 bytes with ASCII letters folded,
/// seed `0x31415926`. An empty name is the unset token.
pub const fn token(name: &str) -> u32 {
    const M: u32 = 0x5bd1_e995;
    let data = name.as_bytes();
    if data.is_empty() {
        return 0;
    }
    let mut h = 0x3141_5926 ^ data.len() as u32;
    let (words, tail) = data.as_chunks::<4>();
    let mut index = 0;
    while index < words.len() {
        let [a, b, c, d] = words[index];
        let lower = [
            a.to_ascii_lowercase(),
            b.to_ascii_lowercase(),
            c.to_ascii_lowercase(),
            d.to_ascii_lowercase(),
        ];
        let mut k = u32::from_le_bytes(lower).wrapping_mul(M);
        k ^= k >> 24;
        h = h.wrapping_mul(M) ^ k.wrapping_mul(M);
        index += 1;
    }
    if !tail.is_empty() {
        let mut index = 0;
        while index < tail.len() {
            h ^= (tail[index].to_ascii_lowercase() as u32) << (8 * index);
            index += 1;
        }
        h = h.wrapping_mul(M);
    }
    h ^= h >> 13;
    h = h.wrapping_mul(M);
    h ^ (h >> 15)
}

fn bounded<'a>(list: &'a [Value], max: usize, what: &str) -> Result<&'a [Value]> {
    if list.len() > max {
        return Err(malformed(WHAT, format!("more than {max} {what}")));
    }
    Ok(list)
}

/// A table of the old layout at the cursor: an offset (from its own field) and a count of
/// `size`-byte records, read with `record`.
fn table<T>(
    data: &[u8],
    c: &mut Cursor<'_>,
    size: usize,
    max: usize,
    mut record: impl FnMut(&mut Cursor<'_>) -> Result<T>,
) -> Result<Vec<T>> {
    let at = c.offset32()?;
    let count = c.len32()?;
    if count == 0 {
        return Ok(Vec::new());
    }
    if count > max {
        return Err(malformed(WHAT, format!("{count} records, more than {max}")));
    }
    let bytes = data
        .get(at..)
        .and_then(|rest| rest.get(..count * size))
        .ok_or_else(|| malformed(WHAT, "records past the block"))?;
    let mut r = Cursor::new(bytes, WHAT);
    (0..count).map(|_| record(&mut r)).collect()
}

#[cfg(test)]
mod tests {
    use super::token;

    #[test]
    fn legacy_phoneme_padding_does_not_change_its_code() {
        let mut data = [0u8; 56];
        data[16..20].copy_from_slice(&4u32.to_le_bytes());
        data[24..28].copy_from_slice(&20u32.to_le_bytes());
        data[28..32].copy_from_slice(&1u32.to_le_bytes());
        data[44..48].copy_from_slice(&0.125f32.to_le_bytes());
        data[48..52].copy_from_slice(&0.25f32.to_le_bytes());
        data[52..54].copy_from_slice(&0x025au16.to_le_bytes());
        data[54..56].fill(0xff);
        let sentence = super::Lipsync::from_data(&data).unwrap();
        assert_eq!(sentence.phonemes[0].code, 0x025a);
    }

    /// The hashes a voice line of Pudge's names its curves by are his flex controllers' names.
    #[test]
    fn tokens_hash_as_source_2_does() {
        assert_eq!(token("outerBrowRaiser"), 2_745_760_859);
        assert_eq!(token("eyeClosedAndLidRaiser"), 2_316_792_926);
        assert_eq!(token("squint"), 2_234_846_163);
        assert_eq!(token("lipStretcher"), 2_177_083_055);
    }
}
