use crate::{
    Budget,
    bytes::Cursor,
    error::{Result, malformed},
};

/// Bound the owned extraction even when a caller supplies a larger budget.
const MAX_WAV_BYTES: usize = 256 << 20;
/// The 8-byte chunk envelope, 36-byte sampler header and one 24-byte sample loop.
const SMPL_BYTES: usize = 8 + 36 + 24;

/// Reserve the maximum extraction cost before accepting an owned RIFF export.
pub(super) fn charge(
    fmt: usize,
    data: usize,
    fact: bool,
    loops: Option<u32>,
    budget: &mut Budget,
) -> Result<()> {
    let overhead = 28 + usize::from(fact) * 12 + usize::from(loops.is_some()) * SMPL_BYTES;
    let total = fmt
        .checked_add(data)
        .and_then(|n| n.checked_add(overhead + (fmt % 2) + (data % 2)))
        .filter(|&n| n <= MAX_WAV_BYTES)
        .ok_or_else(|| malformed("vsnd", "RIFF exceeds extraction limit"))?;
    budget.charge(total)
}

pub(super) fn pcm_format(rate: u32, channels: u16, bits: u16) -> [u8; 16] {
    let block = channels * bits / 8;
    let mut out = [0; 16];
    out[..2].copy_from_slice(&1u16.to_le_bytes());
    out[2..4].copy_from_slice(&channels.to_le_bytes());
    out[4..8].copy_from_slice(&rate.to_le_bytes());
    out[8..12].copy_from_slice(&(rate * u32::from(block)).to_le_bytes());
    out[12..14].copy_from_slice(&block.to_le_bytes());
    out[14..].copy_from_slice(&bits.to_le_bytes());
    out
}

pub(super) fn validate_adpcm(
    header: &[u8],
    rate: u32,
    channels: u16,
    data: &[u8],
    frames: u64,
) -> Result<()> {
    let mut c = Cursor::new(header, "VSND ADPCM");
    if c.u16()? != 2 || !(1..=2).contains(&channels) || c.u16()? != channels || c.u32()? != rate {
        return Err(malformed("vsnd", "ADPCM format, channels or rate"));
    }
    if c.u32()? == 0 {
        return Err(malformed("vsnd", "zero ADPCM average byte rate"));
    }
    let block = usize::from(c.u16()?);
    let bits = c.u16()?;
    let extra = usize::from(c.u16()?);
    if bits != 4 || extra != c.remaining() {
        return Err(malformed("vsnd", "ADPCM WAVEFORMATEX size or bit depth"));
    }
    let per_block = usize::from(c.u16()?);
    let coefficients = usize::from(c.u16()?);
    // The first seven signed 8.8 predictor pairs are prescribed by MS-ADPCM.
    const PRESETS: [[i16; 2]; 7] = [
        [256, 0],
        [512, -256],
        [0, 0],
        [192, 64],
        [240, 0],
        [460, -208],
        [392, -232],
    ];
    if !(PRESETS.len()..=256).contains(&coefficients) || c.remaining() != coefficients * 4 {
        return Err(malformed("vsnd", "ADPCM coefficient table"));
    }
    for pair in PRESETS {
        if [c.u16()? as i16, c.u16()? as i16] != pair {
            return Err(malformed("vsnd", "invalid ADPCM predictor presets"));
        }
    }
    let channels = usize::from(channels);
    let block_samples = |length: usize| {
        length
            .checked_sub(channels * 7)
            .map(|n| 2 + n * 2 / channels)
    };
    if block_samples(block) != Some(per_block) {
        return Err(malformed(
            "vsnd",
            "ADPCM block alignment or samples per block",
        ));
    }
    let size = data.len();
    let tail = size % block;
    let tail_frames = if tail == 0 {
        0
    } else {
        block_samples(tail).ok_or_else(|| malformed("vsnd", "truncated ADPCM block"))?
    };
    if frames > (size / block) as u64 * per_block as u64 + tail_frames as u64 {
        return Err(malformed("vsnd", "ADPCM sample count exceeds audio"));
    }
    // The full-block and tail checks above guarantee a header for every channel.
    if data.chunks(block).any(|chunk| {
        chunk[..channels]
            .iter()
            .any(|&p| usize::from(p) >= coefficients)
    }) {
        return Err(malformed(
            "vsnd",
            "ADPCM predictor outside coefficient table",
        ));
    }
    Ok(())
}

pub(super) fn write(
    format: &[u8],
    data: &[u8],
    fact: Option<u32>,
    rate: u32,
    loops: Option<(u32, u32)>,
) -> Vec<u8> {
    let fmt_pad = format.len() % 2;
    // RIFF chunks must be word-aligned; odd-length data chunks get a trailing zero pad byte.
    let data_pad = data.len() % 2;
    let size = 28
        + format.len()
        + fmt_pad
        + data.len()
        + data_pad
        + usize::from(fact.is_some()) * 12
        + usize::from(loops.is_some()) * SMPL_BYTES;
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&((size - 8) as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&(format.len() as u32).to_le_bytes());
    out.extend_from_slice(format);
    out.resize(out.len() + fmt_pad, 0);
    if let Some(frames) = fact {
        out.extend_from_slice(b"fact\x04\0\0\0");
        out.extend_from_slice(&frames.to_le_bytes());
    }
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(data);
    out.resize(out.len() + data_pad, 0);
    if let Some((start, end)) = loops {
        out.extend_from_slice(&sampler(rate, start, end));
    }
    out
}

fn sampler(rate: u32, start: u32, end: u32) -> [u8; SMPL_BYTES] {
    let mut out = [0; SMPL_BYTES];
    let mut put = |at: usize, value: u32| {
        out[at..at + 4].copy_from_slice(&value.to_le_bytes());
    };
    put(4, (SMPL_BYTES - 8) as u32);
    put(16, (1_000_000_000 + rate / 2) / rate); // Sample period in nanoseconds.
    put(20, 60); // MIDI unity note (middle C).
    put(36, 1); // One forward, indefinitely repeating loop.
    put(52, start);
    put(56, end);
    out[..4].copy_from_slice(b"smpl");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adpcm_validates_block_sizes_and_coefficients_before_wav_export() {
        // Mono block with the seven standard coefficient pairs and four sample frames.
        let mut header = vec![2, 0, 1, 0];
        header.extend_from_slice(&8000u32.to_le_bytes());
        header.extend_from_slice(&16000u32.to_le_bytes());
        header.extend(
            [
                8i16, 4, 32, 4, 7, 256, 0, 512, -256, 0, 0, 192, 64, 240, 0, 460, -208, 392, -232,
            ]
            .into_iter()
            .flat_map(i16::to_le_bytes),
        );
        validate_adpcm(&header, 8000, 1, &[0; 8], 4).unwrap();
        let wave = write(&header, &[0; 8], Some(4), 8000, None);
        assert!(wave.windows(12).any(|s| s == b"fact\x04\0\0\0\x04\0\0\0"));
        for end in 0..header.len() {
            assert!(validate_adpcm(&header[..end], 8000, 1, &[0; 8], 4).is_err());
        }
        assert!(validate_adpcm(&header, 8000, 1, &[0; 6], 4).is_err());
        assert!(validate_adpcm(&header, 8000, 1, &[0; 8], 5).is_err());
        assert!(validate_adpcm(&header, 8000, 2, &[0; 8], 4).is_err());
        header[20] = 0;
        assert!(validate_adpcm(&header, 8000, 1, &[0; 8], 4).is_err());
        assert!(charge(header.len(), usize::MAX, true, None, &mut Budget::default()).is_err());
    }

    #[test]
    fn odd_length_pcm_wav_pads_data_chunk_to_even_riff_boundary() {
        let fmt = [1u8, 0, 1, 0, 0x11, 0x2b, 0, 0, 0x11, 0x2b, 0, 0, 1, 0, 8, 0];
        let wav = write(&fmt, &[0x80, 0x81, 0x82], None, 11_025, None);
        assert_eq!(wav.len(), 44 + 3 + 1);
        assert_eq!(u32::from_le_bytes(wav[4..8].try_into().unwrap()), 40);
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), 3);
        assert_eq!(&wav[44..47], &[0x80, 0x81, 0x82]);
        assert_eq!(wav[47], 0);
    }
}
