use std::borrow::Cow;

use super::{mp3, wav};
use crate::budget::Budget;
use crate::bytes::Cursor;
use crate::error::{Result, malformed};
use crate::kv3::Value;
use crate::resource::{ExternalRef, Resource};

const WHAT: &str = "vsnd";
const MAX_RATE: u32 = 384_000;
const MAX_CHANNELS: u16 = 8;

/// The kind of audio file a sound is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SoundFormat {
    /// PCM or Microsoft ADPCM samples in RIFF/WAVE.
    Wav,
    /// An MP3 file.
    Mp3,
    /// A compiled voice graph which selects or synthesizes its audio.
    Container,
}

/// A procedural voice container, including its authored switch branches or VMix settings.
#[derive(Clone, Debug)]
pub struct VoiceContainer {
    /// The complete authored CTRL tree.
    pub control: Value,
    /// Resource IDs and paths referenced by the graph, in RERL order.
    pub references: Vec<ExternalRef>,
}

#[derive(Clone, Copy, Debug)]
enum Codec<'a> {
    Pcm(u16),
    Mp3,
    Adpcm(&'a [u8]),
}

#[derive(Clone, Debug)]
enum Payload<'a> {
    Stream(Codec<'a>),
    Container(VoiceContainer),
}

/// A sound of a `vsnd_c`, with the audio data it holds (borrowed from the file).
#[derive(Clone, Debug)]
pub struct Sound<'a> {
    payload: Payload<'a>,
    sample_rate: u32,
    channels: u16,
    samples: u64,
    duration: f32,
    loop_start: Option<u32>,
    loop_end: Option<u32>,
    data: &'a [u8],
}

impl<'a> Sound<'a> {
    /// Reads the sound of a `vsnd_c`: older files describe it in a small binary `DATA` block,
    /// newer ones in a KV3 `CTRL` block. PCM, ADPCM and MP3 streams follow the resource.
    /// Procedural sounds retain their control graph and its dependencies.
    pub fn parse(bytes: &'a [u8], budget: &mut Budget) -> Result<Self> {
        let resource = Resource::parse_in(bytes, budget)?;
        let audio = resource.trailing();
        let info = match resource.kv3_in(b"CTRL", budget) {
            Some(ctrl) => {
                let root = ctrl?.root;
                let class = root.str_field("_class");
                if matches!(
                    class,
                    Some("CVoiceContainerSwitch" | "CVoiceContainerVMixSnd")
                ) || class.is_some_and(|c| {
                    c.starts_with("CVoiceContainer")
                        && c != "CVoiceContainerDefault"
                        && audio.is_empty()
                        && root.get("m_vSound").is_some_and(|meta| {
                            meta.usize_field("m_nStreamingSize") == Some(0)
                                && meta.usize_field("m_nSampleCount") == Some(0)
                                && meta.usize_field("m_nChannels") == Some(0)
                        })
                }) {
                    return Self::from_graph(bytes, &resource, root, budget);
                }
                Info::from_ctrl(&root)?
            }
            None => Info::from_data(
                resource
                    .block(b"DATA")
                    .ok_or_else(|| malformed(WHAT, "no DATA or CTRL block"))?,
                resource.version(),
            )?,
        };
        if !info.duration.is_finite() || info.duration < 0.0 {
            return Err(malformed(WHAT, "invalid sound duration"));
        }
        let data = audio.get(..info.size).ok_or_else(|| {
            malformed(
                WHAT,
                format!("{} audio bytes of {}", audio.len(), info.size),
            )
        })?;
        let (sample_rate, channels) = match info.codec {
            Codec::Pcm(bits) => {
                let block = usize::from(info.channels) * usize::from(bits / 8);
                if info.channels == 0
                    || info.channels > MAX_CHANNELS
                    || !data.len().is_multiple_of(block)
                {
                    return Err(malformed(WHAT, "PCM channels or size"));
                }
                wav::charge(16, data.len(), false, info.loop_start, budget)?;
                (info.rate, info.channels)
            }
            Codec::Adpcm(header) => {
                wav::charge(header.len(), data.len(), true, info.loop_start, budget)?;
                wav::validate_adpcm(header, info.rate, info.channels, data, info.samples)?;
                (info.rate, info.channels)
            }
            Codec::Mp3 => mp3::first_frame(data)?,
        };
        if sample_rate == 0 || sample_rate > MAX_RATE {
            return Err(malformed(WHAT, format!("sample rate {sample_rate}")));
        }
        Ok(Self {
            payload: Payload::Stream(info.codec),
            sample_rate,
            channels,
            samples: info.samples,
            duration: info.duration,
            loop_start: info.loop_start,
            loop_end: info.loop_end,
            data,
        })
    }

    fn from_graph(
        bytes: &'a [u8],
        resource: &Resource,
        root: Value,
        budget: &mut Budget,
    ) -> Result<Self> {
        if !resource.trailing().is_empty()
            || root.get("m_vSound").is_some_and(|meta| {
                meta.usize_field("m_nStreamingSize") != Some(0)
                    || meta.usize_field("m_nSampleCount") != Some(0)
            })
        {
            return Err(malformed(WHAT, "procedural graph with inline samples"));
        }
        match root.str_field("_class") {
            Some("CVoiceContainerSwitch") => {
                let branches = root
                    .get("m_soundsToPlay")
                    .and_then(Value::as_array)
                    .ok_or_else(|| malformed(WHAT, "missing switch branches"))?;
                if branches.len() > 65_536 || branches.iter().any(|b| b.as_object().is_none()) {
                    return Err(malformed(WHAT, "invalid switch branches"));
                }
            }
            Some("CVoiceContainerVMixSnd")
                if root.get("m_graphDesc").and_then(Value::as_object).is_none() =>
            {
                return Err(malformed(WHAT, "missing VMix graph description"));
            }
            _ => {}
        }
        let references = resource.external_refs_in(budget)?;
        Ok(Self {
            payload: Payload::Container(VoiceContainer {
                control: root,
                references,
            }),
            sample_rate: 0,
            channels: 0,
            samples: 0,
            duration: 0.0,
            loop_start: None,
            loop_end: None,
            data: bytes,
        })
    }

    /// The procedural graph when this sound selects or generates its samples.
    pub fn container(&self) -> Option<&VoiceContainer> {
        match &self.payload {
            Payload::Container(graph) => Some(graph),
            _ => None,
        }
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
        match self.payload {
            Payload::Stream(Codec::Pcm(_) | Codec::Adpcm(_)) => SoundFormat::Wav,
            Payload::Stream(Codec::Mp3) => SoundFormat::Mp3,
            Payload::Container(_) => SoundFormat::Container,
        }
    }

    /// The file extension, including `vsnd_c` for a compiled graph.
    pub fn extension(&self) -> &'static str {
        match self.format() {
            SoundFormat::Wav => "wav",
            SoundFormat::Mp3 => "mp3",
            SoundFormat::Container => "vsnd_c",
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

    /// Encoded bits per sample of PCM and ADPCM sounds. MP3 and graphs report zero.
    pub fn bits_per_sample(&self) -> u16 {
        match self.payload {
            Payload::Stream(Codec::Pcm(bits)) => bits,
            Payload::Stream(Codec::Adpcm(_)) => 4,
            _ => 0,
        }
    }

    /// Samples per channel, as the file declares.
    pub fn samples(&self) -> u64 {
        self.samples
    }

    /// Length in seconds, as the file declares.
    pub fn duration(&self) -> f32 {
        self.duration
    }

    /// The extracted WAV or MP3. A procedural graph returns its original compiled resource.
    pub fn file(&self) -> Cow<'a, [u8]> {
        let frames = match self.payload {
            Payload::Stream(Codec::Pcm(bits)) => {
                (self.data.len() / usize::from(self.channels * bits / 8)) as u64
            }
            _ => self.samples,
        };
        let loops = self
            .loop_start
            .zip(
                self.loop_end
                    .or_else(|| u32::try_from(frames.checked_sub(1)?).ok()),
            )
            .filter(|&(start, end)| start <= end && u64::from(end) < frames);
        match self.payload {
            Payload::Stream(Codec::Mp3) | Payload::Container(_) => Cow::Borrowed(self.data),
            Payload::Stream(Codec::Pcm(bits)) => Cow::Owned(wav::write(
                &wav::pcm_format(self.sample_rate, self.channels, bits),
                self.data,
                None,
                self.sample_rate,
                loops,
            )),
            Payload::Stream(Codec::Adpcm(header)) => Cow::Owned(wav::write(
                header,
                self.data,
                Some(self.samples as u32),
                self.sample_rate,
                loops,
            )),
        }
    }
}

/// What a `vsnd_c` says about its sound.
struct Info<'a> {
    codec: Codec<'a>,
    rate: u32,
    channels: u16,
    samples: u64,
    duration: f32,
    loop_start: Option<u32>,
    loop_end: Option<u32>,
    /// Bytes of audio after the resource.
    size: usize,
}

impl<'a> Info<'a> {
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
        let codec = match sound.str_field("m_nFormat") {
            Some("PCM16") => Codec::Pcm(16),
            Some("PCM8") => Codec::Pcm(8),
            Some("MP3") => Codec::Mp3,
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
            codec,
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
    fn from_data(data: &'a [u8], version: u16) -> Result<Self> {
        let mut c = Cursor::new(data, WHAT);
        let packed = c.u32()?;
        let loop_start = u32::try_from(c.i32()?).ok();
        let samples = u64::from(c.u32()?);
        let duration = c.f32()?;
        c.take(4)?; // Sentence pointer.
        let header_at = c.offset32()?;
        let header_len = c.len32()?;
        let adpcm = || {
            let header = data
                .get(header_at..)
                .and_then(|b| b.get(..header_len))
                .ok_or_else(|| malformed(WHAT, "ADPCM header outside DATA"))?;
            Ok::<_, crate::Error>(Codec::Adpcm(header))
        };
        let size = c.len32()?;
        let loop_end = if version >= 4 {
            data.get(44..)
                .and_then(<[u8]>::first_chunk::<4>)
                .and_then(|bytes| u32::try_from(i32::from_le_bytes(*bytes)).ok())
        } else {
            None
        };
        let field = |low: u32, width: u32| (packed >> low) & ((1 << width) - 1);
        let (codec, rate, channels) = if version >= 4 {
            let codec = match field(16, 8) {
                0 => Codec::Pcm(16),
                1 => Codec::Pcm(8),
                2 => Codec::Mp3,
                3 => adpcm()?,
                other => return Err(malformed(WHAT, format!("audio format {other}"))),
            };
            (codec, field(0, 16), field(24, 8) as u16)
        } else {
            let codec = match field(0, 2) {
                1 if field(12, 2) == 2 => adpcm()?,
                1 => Codec::Pcm(field(2, 5) as u16),
                2 => Codec::Mp3,
                other => return Err(malformed(WHAT, format!("audio file type {other}"))),
            };
            (codec, field(14, 17), field(7, 2) as u16)
        };
        if matches!(codec, Codec::Pcm(bits) if bits != 8 && bits != 16) {
            return Err(malformed(WHAT, "PCM that is not 8 or 16 bits"));
        }
        // The first layout has no loop end, and its compiler wrote 0 into the loop start of every
        // MP3 clip (27 442 of them in build 6997, 26 767 of them voice lines; none holds -1 or a
        // later start, as a PCM clip of the same layout does). A loop that begins at the first
        // frame and never ends cannot be told from that, so it is no loop.
        let loop_start =
            loop_start.filter(|&start| start > 0 || version > 1 || !matches!(codec, Codec::Mp3));
        Ok(Self {
            codec,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn graph(branches: &str) -> Vec<u8> {
        let ctrl = format!(
            "<!-- kv3 -->\n{{ _class = \"CVoiceContainerSwitch\" m_soundsToPlay = {branches} }}"
        );
        let mut data = (28 + ctrl.len() as u32).to_le_bytes().to_vec();
        data.extend_from_slice(&[12, 0, 5, 0]);
        data.extend([8u32, 1].into_iter().flat_map(u32::to_le_bytes));
        data.extend_from_slice(b"CTRL");
        data.extend(
            [8u32, ctrl.len() as u32]
                .into_iter()
                .flat_map(u32::to_le_bytes),
        );
        data.extend_from_slice(ctrl.as_bytes());
        data
    }

    #[test]
    fn audit_adpcm_checks_preset_table_predictors_and_average_rate() {
        let coefficients = [
            (256i16, 0i16),
            (512, -256),
            (0, 0),
            (192, 64),
            (240, 0),
            (460, -208),
            (392, -232),
        ];
        let make = |pairs: &[(i16, i16)], predictor: u8, average: u32| {
            let mut fmt = vec![2, 0, 1, 0];
            fmt.extend(8000u32.to_le_bytes());
            fmt.extend(average.to_le_bytes());
            let n = pairs.len() as u16;
            fmt.extend(
                [8u16, 4, 4 + 4 * n, 4, n]
                    .into_iter()
                    .flat_map(u16::to_le_bytes),
            );
            for &(a, b) in pairs {
                fmt.extend(a.to_le_bytes());
                fmt.extend(b.to_le_bytes());
            }
            let mut data = [
                8000 | 3 << 16 | 1 << 24,
                u32::MAX,
                7,
                0,
                0,
                28,
                fmt.len() as u32,
                16,
                0,
                0,
                0,
                u32::MAX,
            ]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
            data.extend(fmt);
            let mut file = ((28 + data.len()) as u32).to_le_bytes().to_vec();
            file.extend([12, 0, 4, 0]);
            file.extend([8u32, 1].into_iter().flat_map(u32::to_le_bytes));
            file.extend(b"DATA");
            file.extend(
                [8, data.len() as u32]
                    .into_iter()
                    .flat_map(u32::to_le_bytes),
            );
            file.extend(data);
            file.extend([0, 16, 0, 0, 0, 0, 0, 0, predictor, 16, 0, 0, 0, 0, 0, 0]);
            file
        };
        let accepts = |pairs: &[(i16, i16)], index, avg| {
            Sound::parse(&make(pairs, index, avg), &mut Budget::default()).is_ok()
        };
        assert!(accepts(&coefficients, 6, 16000));
        let mut extended = coefficients.to_vec();
        extended.push((128, 128));
        assert!(accepts(&extended, 7, 16000));
        assert!(!accepts(&coefficients, 7, 16000));
        assert!(!accepts(&coefficients[..6], 0, 16000));
        extended.swap(0, 1);
        assert!(!accepts(&extended, 0, 16000));
        assert!(!accepts(&coefficients, 0, 0));
    }

    #[test]
    fn audit_stream_durations_are_finite_nonnegative_seconds() {
        let mut file = 76u32.to_le_bytes().to_vec();
        file.extend([12, 0, 4, 0]);
        file.extend([8u32, 1].into_iter().flat_map(u32::to_le_bytes));
        file.extend(b"DATA");
        file.extend([8u32, 48].into_iter().flat_map(u32::to_le_bytes));
        file.extend(
            [
                8000u32 | 1 << 24,
                u32::MAX,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                u32::MAX,
            ]
            .into_iter()
            .flat_map(u32::to_le_bytes),
        );
        assert_eq!(
            Sound::parse(&file, &mut Budget::default())
                .unwrap()
                .duration(),
            0.0
        );
        for value in [f32::NAN, f32::INFINITY, -1.0] {
            file[40..44].copy_from_slice(&value.to_le_bytes());
            assert!(Sound::parse(&file, &mut Budget::default()).is_err());
        }
    }

    /// A sound without audio samples that is described by a `DATA` block: of version 1 (the first
    /// layout) with a PCM or an MP3 stream, or of version 4 with PCM; `loop_end` is only read by
    /// version 4.
    fn data_sound(version: u16, mp3: bool, loop_start: i32, loop_end: i32) -> Vec<u8> {
        let packed = match (version, mp3) {
            (4, _) => 8000u32 | 1 << 24,
            (_, true) => 2 | 44100 << 14,
            (_, false) => 1 | 16 << 2 | 1 << 7 | 8000 << 14,
        };
        let size = if mp3 { 4 } else { 0 };
        let words = [
            packed,
            loop_start as u32,
            0,
            0,
            0,
            0,
            0,
            size,
            0,
            0,
            0,
            loop_end as u32,
        ];
        let mut file = 76u32.to_le_bytes().to_vec();
        file.extend(12u16.to_le_bytes());
        file.extend(version.to_le_bytes());
        file.extend([8u32, 1].into_iter().flat_map(u32::to_le_bytes));
        file.extend(b"DATA");
        file.extend([8u32, 48].into_iter().flat_map(u32::to_le_bytes));
        file.extend(words.into_iter().flat_map(u32::to_le_bytes));
        if mp3 {
            file.extend([0xFF, 0xFB, 0x90, 0xC4]);
        }
        file
    }

    fn loop_points(file: &[u8]) -> (Option<u32>, Option<u32>) {
        let sound = Sound::parse(file, &mut Budget::default()).unwrap();
        (sound.loop_start(), sound.loop_end())
    }

    #[test]
    fn first_layout_mp3_loop_start_zero_is_the_compilers_no_loop() {
        assert_eq!(loop_points(&data_sound(1, true, 0, 0)), (None, None));
    }

    #[test]
    fn first_layout_mp3_loop_start_after_the_first_frame_is_a_loop() {
        assert_eq!(loop_points(&data_sound(1, true, 120, 0)), (Some(120), None));
    }

    #[test]
    fn first_layout_pcm_loop_start_zero_is_a_loop_from_the_first_frame() {
        assert_eq!(loop_points(&data_sound(1, false, 0, 0)), (Some(0), None));
    }

    #[test]
    fn first_layout_pcm_loop_start_minus_one_is_no_loop() {
        assert_eq!(loop_points(&data_sound(1, false, -1, 0)), (None, None));
    }

    #[test]
    fn version_four_loop_from_the_first_frame_keeps_its_end() {
        assert_eq!(
            loop_points(&data_sound(4, false, 0, 99)),
            (Some(0), Some(99))
        );
    }

    #[test]
    fn version_four_loop_start_minus_one_is_no_loop() {
        assert_eq!(loop_points(&data_sound(4, false, -1, 0)), (None, Some(0)));
    }

    #[test]
    fn switch_retains_ordered_branches_and_refuses_bad_streams() {
        let mut data = graph(r#"[{ m_sound = "a.vsnd" }, { m_sound = "b.vsnd" }]"#);
        let sound = Sound::parse(&data, &mut Budget::default()).unwrap();
        assert_eq!(sound.format(), SoundFormat::Container);
        assert_eq!(sound.file().as_ref(), data);
        let graph_data = sound.container().unwrap();
        assert_eq!(
            graph_data.control.array("m_soundsToPlay")[1].str_field("m_sound"),
            Some("b.vsnd")
        );
        assert!(Sound::parse(&data, &mut Budget::new(8)).is_err());
        data.push(1);
        assert!(Sound::parse(&data, &mut Budget::default()).is_err());
        for bad in ["{}", "[1]", "[{"] {
            assert!(Sound::parse(&graph(bad), &mut Budget::default()).is_err());
        }
    }

    #[test]
    fn procedural_voice_containers_beyond_switch_and_vmix_parse_as_container() {
        let body = br#"<!-- kv3 -->{
            _class = "CVoiceContainerParameterBlender"
            m_vSound = { m_nRate = 0 m_nFormat = "PCM16" m_nChannels = 0 m_nSampleCount = 0 m_nStreamingSize = 0 m_flDuration = 0.0 }
        }"#;
        let total = (28 + body.len()) as u32;
        let mut wire = Vec::new();
        wire.extend_from_slice(&total.to_le_bytes());
        wire.extend_from_slice(&12u16.to_le_bytes());
        wire.extend_from_slice(&0u16.to_le_bytes());
        wire.extend_from_slice(&8u32.to_le_bytes());
        wire.extend_from_slice(&1u32.to_le_bytes());
        wire.extend_from_slice(b"CTRL");
        wire.extend_from_slice(&8u32.to_le_bytes());
        wire.extend_from_slice(&(body.len() as u32).to_le_bytes());
        wire.extend_from_slice(body);
        let sound = Sound::parse(&wire, &mut Budget::default()).unwrap();
        assert_eq!(sound.format(), SoundFormat::Container);
        assert_eq!(
            sound.container().unwrap().control.str_field("_class"),
            Some("CVoiceContainerParameterBlender")
        );
    }
}
