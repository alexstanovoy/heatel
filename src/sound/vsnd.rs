use std::borrow::Cow;

use super::{mp3, wav};
use crate::budget::Budget;
use crate::bytes::Cursor;
use crate::error::{Result, malformed};
use crate::kv3::Value;
use crate::resource::Resource;

const WHAT: &str = "vsnd";
const MAX_RATE: u32 = 384_000;
const MAX_CHANNELS: u16 = 8;

/// The kind of audio file a sound is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SoundFormat {
    /// Uncompressed 8- or 16-bit samples.
    Wav,
    /// An MP3 file.
    Mp3,
}

/// A sound of a `vsnd_c`, with the audio data it holds (borrowed from the file).
#[derive(Clone, Debug)]
pub struct Sound<'a> {
    format: SoundFormat,
    sample_rate: u32,
    channels: u16,
    bits: u16,
    samples: u64,
    duration: f32,
    loop_start: Option<u32>,
    loop_end: Option<u32>,
    data: &'a [u8],
}

impl<'a> Sound<'a> {
    /// Reads the sound of a `vsnd_c`: older files describe it in a small binary `DATA` block,
    /// newer ones in a KV3 `CTRL` block; the audio follows the resource either way. Only PCM and
    /// MP3 sounds are supported; others are errors. The `CTRL` block is decoded within
    /// `budget`.
    pub fn parse(bytes: &'a [u8], budget: &mut Budget) -> Result<Self> {
        let resource = Resource::parse(bytes)?;
        let audio = resource.trailing();
        let info = match resource.kv3_in(b"CTRL", budget) {
            Some(ctrl) => Info::from_ctrl(&ctrl?.root)?,
            None => Info::from_data(
                resource
                    .block(b"DATA")
                    .ok_or_else(|| malformed(WHAT, "no DATA or CTRL block"))?,
                resource.version(),
            )?,
        };
        let data = audio.get(..info.size).ok_or_else(|| {
            malformed(
                WHAT,
                format!("{} audio bytes of {}", audio.len(), info.size),
            )
        })?;
        let (format, sample_rate, channels, bits) = match info.pcm_bits {
            Some(bits) => {
                let block = usize::from(info.channels) * usize::from(bits / 8);
                if info.channels == 0 || info.channels > MAX_CHANNELS || data.len() % block != 0 {
                    return Err(malformed(WHAT, "PCM channels or size"));
                }
                (SoundFormat::Wav, info.rate, info.channels, bits)
            }
            None => {
                let (rate, channels) = mp3::first_frame(data)?;
                (SoundFormat::Mp3, rate, channels, 0)
            }
        };
        if sample_rate == 0 || sample_rate > MAX_RATE {
            return Err(malformed(WHAT, format!("sample rate {sample_rate}")));
        }
        Ok(Self {
            format,
            sample_rate,
            channels,
            bits,
            samples: info.samples,
            duration: info.duration,
            loop_start: info.loop_start,
            loop_end: info.loop_end,
            data,
        })
    }

    /// Whether the sound repeats until it is stopped: it has a loop start.
    pub fn looping(&self) -> bool {
        self.loop_start.is_some()
    }

    /// The authored first loop sample frame, when present.
    pub fn loop_start(&self) -> Option<u32> {
        self.loop_start
    }

    /// The authored inclusive end sample frame, when the layout stores it.
    pub fn loop_end(&self) -> Option<u32> {
        self.loop_end
    }

    /// The kind of audio file it holds.
    pub fn format(&self) -> SoundFormat {
        self.format
    }

    /// `"wav"` or `"mp3"`: the extension of [`file`](Self::file).
    pub fn extension(&self) -> &'static str {
        match self.format {
            SoundFormat::Wav => "wav",
            SoundFormat::Mp3 => "mp3",
        }
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// How many channels.
    pub fn channels(&self) -> u16 {
        self.channels
    }

    /// Bits per sample of PCM sounds, 0 for MP3.
    pub fn bits_per_sample(&self) -> u16 {
        self.bits
    }

    /// Samples per channel, as the file declares.
    pub fn samples(&self) -> u64 {
        self.samples
    }

    /// Length in seconds, as the file declares.
    pub fn duration(&self) -> f32 {
        self.duration
    }

    /// The audio file: an MP3 stream as stored, or PCM samples in a WAV with their loop metadata.
    pub fn file(&self) -> Cow<'a, [u8]> {
        match self.format {
            SoundFormat::Mp3 => Cow::Borrowed(self.data),
            SoundFormat::Wav => Cow::Owned(wav::pcm(
                self.sample_rate,
                self.channels,
                self.bits,
                self.data,
                self.loop_start,
                self.loop_end,
            )),
        }
    }
}

/// What a `vsnd_c` says about its sound.
struct Info {
    /// Bits per sample when the audio is PCM; none for MP3.
    pcm_bits: Option<u16>,
    rate: u32,
    channels: u16,
    samples: u64,
    duration: f32,
    loop_start: Option<u32>,
    loop_end: Option<u32>,
    /// Bytes of audio after the resource.
    size: usize,
}

impl Info {
    /// The newer layout: `CTRL.m_vSound`.
    fn from_ctrl(root: &Value) -> Result<Self> {
        let sound = root
            .get("m_vSound")
            .ok_or_else(|| malformed(WHAT, "CTRL has no m_vSound"))?;
        let number = |key: &str| {
            sound
                .get(key)
                .and_then(Value::as_u64)
                .ok_or_else(|| malformed(WHAT, format!("no {key}")))
        };
        let pcm_bits = match sound.str_field("m_nFormat") {
            Some("PCM16") => Some(16),
            Some("PCM8") => Some(8),
            Some("MP3") => None,
            other => return Err(malformed(WHAT, format!("unsupported format {other:?}"))),
        };
        let loop_point = |key| {
            sound
                .get(key)
                .and_then(Value::as_i64)
                .and_then(|sample| i32::try_from(sample).ok())
                .and_then(|sample| u32::try_from(sample).ok())
        };
        Ok(Self {
            pcm_bits,
            rate: u32::try_from(number("m_nRate")?).map_err(|_| malformed(WHAT, "rate"))?,
            channels: u16::try_from(number("m_nChannels")?)
                .map_err(|_| malformed(WHAT, "channels"))?,
            samples: number("m_nSampleCount")?,
            duration: sound
                .get("m_flDuration")
                .and_then(Value::as_f64)
                .ok_or_else(|| malformed(WHAT, "no m_flDuration"))? as f32,
            loop_start: loop_point("m_nLoopStart"),
            loop_end: loop_point("m_nLoopEnd"),
            size: sound
                .usize_field("m_nStreamingSize")
                .ok_or_else(|| malformed(WHAT, "size"))?,
        })
    }

    /// The older layouts, a small binary `DATA` block: a first word that says the format (see
    /// below), the loop start (or -1), the sample count, the duration (f32) and, at byte 28,
    /// the audio size. Version 4 adds a loop end at byte 44.
    /// Resource version 4 starts with the rate (u16), the format (0 PCM16, 1 PCM8, 2 MP3) and
    /// the channels (one byte each); version 1 with a bit-packed word: file type (2 bits; 1 is
    /// PCM, 2 is MP3), bits per sample (5), channels (2), sample size (3), format (2), rate (17).
    /// MP3 files tell their rate and channels in the stream.
    fn from_data(data: &[u8], version: u16) -> Result<Self> {
        let mut c = Cursor::new(data, WHAT);
        let packed = c.u32()?;
        let loop_start = u32::try_from(c.i32()?).ok();
        let samples = u64::from(c.u32()?);
        let duration = f32::from_bits(c.u32()?);
        c.take(12)?;
        let size = c.len32()?;
        let loop_end = if version >= 4 {
            data.get(44..)
                .and_then(<[u8]>::first_chunk::<4>)
                .and_then(|bytes| u32::try_from(i32::from_le_bytes(*bytes)).ok())
        } else {
            None
        };
        let field = |low: u32, width: u32| (packed >> low) & ((1 << width) - 1);
        let (pcm_bits, rate, channels) = if version >= 4 {
            let bits = match field(16, 8) {
                0 => Some(16),
                1 => Some(8),
                2 => None,
                other => return Err(malformed(WHAT, format!("audio format {other}"))),
            };
            (bits, field(0, 16), field(24, 8) as u16)
        } else {
            let bits = match field(0, 2) {
                1 => Some(field(2, 5) as u16),
                2 => None,
                other => return Err(malformed(WHAT, format!("audio file type {other}"))),
            };
            (bits, field(14, 17), field(7, 2) as u16)
        };
        if pcm_bits.is_some_and(|bits| bits != 8 && bits != 16) {
            return Err(malformed(WHAT, "PCM that is not 8 or 16 bits"));
        }
        Ok(Self {
            pcm_bits,
            rate,
            channels,
            samples,
            duration,
            loop_start,
            loop_end,
            size,
        })
    }
}
