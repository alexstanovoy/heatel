/// The 8-byte chunk envelope, 36-byte sampler header and one 24-byte sample loop.
const SMPL_BYTES: usize = 8 + 36 + 24;

pub(super) fn pcm(
    rate: u32,
    channels: u16,
    bits: u16,
    data: &[u8],
    loop_start: Option<u32>,
    loop_end: Option<u32>,
) -> Vec<u8> {
    // Limit the RIFF size and the allocation, then truncate at a whole PCM frame.
    let mut limit = (u32::MAX as usize - 36).min(isize::MAX as usize - 44);
    if loop_start.is_some() {
        limit -= SMPL_BYTES + 1;
    }
    let block = usize::from(channels * bits / 8);
    let len = data.len().min(limit);
    let len = len - len % block;
    let loop_points = loop_start.and_then(|start| {
        let last = (len as u32 / block as u32).checked_sub(1)?;
        let end = loop_end.unwrap_or(last);
        (start <= end && end <= last).then_some((start, end))
    });
    let extra = loop_points.map_or(0, |_| len % 2 + SMPL_BYTES);
    let mut out = Vec::with_capacity(44 + len + extra);
    out.extend_from_slice(&header(rate, channels, bits, len as u32, extra as u32));
    out.extend_from_slice(&data[..len]);
    if let Some((start, end)) = loop_points {
        // RIFF word-aligns the next chunk without including the pad byte in data's size.
        out.resize(44 + len + len % 2, 0);
        out.extend_from_slice(&sampler(rate, start, end));
    }
    out
}

/// The 44 bytes that precede PCM samples in a canonical WAV file.
fn header(rate: u32, channels: u16, bits: u16, data_len: u32, extra: u32) -> [u8; 44] {
    let block = channels * bits / 8;
    let mut out = [0u8; 44];
    let mut put = |at: usize, bytes: &[u8]| out[at..at + bytes.len()].copy_from_slice(bytes);
    put(0, b"RIFF");
    put(4, &(36 + data_len + extra).to_le_bytes());
    put(8, b"WAVEfmt ");
    put(16, &16u32.to_le_bytes());
    put(20, &1u16.to_le_bytes()); // PCM
    put(22, &channels.to_le_bytes());
    put(24, &rate.to_le_bytes());
    put(28, &(rate * u32::from(block)).to_le_bytes());
    put(32, &block.to_le_bytes());
    put(34, &bits.to_le_bytes());
    put(36, b"data");
    put(40, &data_len.to_le_bytes());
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
