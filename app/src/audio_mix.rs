//! Microphone audio brought into the recording's format and mixed into the
//! system-audio stream (pure logic; the WASAPI side is in `mic`).
//!
//! The recording carries one track of s16 stereo at `AUDIO_RATE`. A mic can
//! deliver any common PCM layout, so its packets are decoded to f32, remixed
//! to stereo and resampled, then laid on a `MicTimeline` by their QPC stamps.
//! System-audio packets pick up the mic samples for the same span of time, so
//! both stay in step with each other and with the video.

use std::collections::VecDeque;

use crate::encoder::{AUDIO_BLOCK, AUDIO_RATE};

/// Sample encodings a capture device's mix format can use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleFormat {
    I16,
    I24,
    I32,
    F32,
}

impl SampleFormat {
    /// From a wave format's bits per sample and whether it is IEEE float.
    pub fn from_wave(bits: u16, float: bool) -> Option<Self> {
        match (bits, float) {
            (16, false) => Some(Self::I16),
            (24, false) => Some(Self::I24),
            (32, false) => Some(Self::I32),
            (32, true) => Some(Self::F32),
            _ => None,
        }
    }
    pub fn bytes(self) -> usize {
        match self {
            Self::I16 => 2,
            Self::I24 => 3,
            Self::I32 | Self::F32 => 4,
        }
    }
}

/// Interleaved little-endian samples to f32 in [-1, 1]. A trailing partial
/// sample is ignored.
pub fn decode(data: &[u8], fmt: SampleFormat) -> Vec<f32> {
    let b = fmt.bytes();
    data.chunks_exact(b)
        .map(|s| match fmt {
            SampleFormat::I16 => i16::from_le_bytes([s[0], s[1]]) as f32 / 32768.0,
            SampleFormat::I24 => (i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8) as f32 / 8_388_608.0,
            SampleFormat::I32 => i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f32 / 2_147_483_648.0,
            SampleFormat::F32 => f32::from_le_bytes([s[0], s[1], s[2], s[3]]),
        })
        .collect()
}

/// Interleaved frames of `channels` to stereo: mono goes to both sides, and
/// past two channels the front left and right are kept.
pub fn to_stereo(samples: &[f32], channels: usize) -> Vec<f32> {
    match channels {
        0 => Vec::new(),
        1 => samples.iter().flat_map(|&s| [s, s]).collect(),
        2 => samples[..samples.len() / 2 * 2].to_vec(),
        n => samples.chunks_exact(n).flat_map(|f| [f[0], f[1]]).collect(),
    }
}

pub fn to_i16(s: f32) -> i16 {
    if s.is_nan() { 0 } else { (s * 32768.0).round().clamp(-32768.0, 32767.0) as i16 }
}

/// Highest mic volume setting, in percent.
pub const MAX_MIC_VOLUME: u32 = 200;

/// A mic volume setting (percent) as a sample multiplier.
pub fn gain_of(volume: u32) -> f32 {
    volume.min(MAX_MIC_VOLUME) as f32 / 100.0
}

/// A sample at `gain`, clipped to the s16 range.
pub fn scale(s: i16, gain: f32) -> i16 {
    if gain == 1.0 { s } else { (s as f32 * gain).round().clamp(-32768.0, 32767.0) as i16 }
}

/// Lowest level a meter shows, in dBFS.
const METER_FLOOR_DB: f32 = -60.0;

/// The loudest sample of `frames` on a meter scale: 0 at -60 dBFS or below,
/// 1 at full scale, even steps in decibels between.
pub fn meter_level(frames: &[[i16; 2]]) -> f32 {
    let peak = frames.iter().flatten().map(|s| s.unsigned_abs()).max().unwrap_or(0);
    if peak == 0 {
        return 0.0;
    }
    let db = 20.0 * (peak as f32 / 32768.0).log10();
    ((db - METER_FLOOR_DB) / -METER_FLOOR_DB).clamp(0.0, 1.0)
}

/// Streaming linear-interpolation resampler for stereo f32 frames. It keeps
/// the last input frame and the fractional read position between calls, so
/// feeding a stream in pieces gives the same output as feeding it whole.
#[derive(Debug, Clone)]
pub struct Resampler {
    from: u32,
    to: u32,
    /// Read position in input frames, relative to `prev` (or to the first
    /// frame of the next call when there is no `prev` yet).
    phase: f64,
    prev: Option<[f32; 2]>,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Self {
        Self { from: from.max(1), to: to.max(1), phase: 0.0, prev: None }
    }

    pub fn process(&mut self, input: &[f32]) -> Vec<f32> {
        if self.from == self.to {
            return input[..input.len() / 2 * 2].to_vec();
        }
        let mut frames: Vec<[f32; 2]> = Vec::with_capacity(input.len() / 2 + 1);
        frames.extend(self.prev);
        frames.extend(input.chunks_exact(2).map(|f| [f[0], f[1]]));
        if frames.is_empty() {
            return Vec::new();
        }
        let step = self.from as f64 / self.to as f64;
        let last = frames.len() - 1;
        let mut out = Vec::with_capacity(((input.len() / 2) as f64 / step) as usize * 2 + 4);
        while self.phase < last as f64 {
            let i = self.phase as usize;
            let f = (self.phase - i as f64) as f32;
            let (a, b) = (frames[i], frames[i + 1]);
            out.push(a[0] + (b[0] - a[0]) * f);
            out.push(a[1] + (b[1] - a[1]) * f);
            self.phase += step;
        }
        self.phase -= last as f64;
        self.prev = Some(frames[last]);
        out
    }
}

/// A capture device's packets to s16 stereo frames at `AUDIO_RATE`.
#[derive(Debug, Clone)]
pub struct MicConverter {
    fmt: SampleFormat,
    channels: usize,
    resampler: Resampler,
}

impl MicConverter {
    pub fn new(fmt: SampleFormat, channels: usize, rate: u32) -> Self {
        Self { fmt, channels: channels.max(1), resampler: Resampler::new(rate, AUDIO_RATE) }
    }

    /// Whether packets are already in the recording's format.
    pub fn is_passthrough(&self) -> bool {
        self.fmt == SampleFormat::I16 && self.channels == 2 && self.resampler.from == self.resampler.to
    }

    pub fn convert(&mut self, data: &[u8]) -> Vec<[i16; 2]> {
        let stereo = to_stereo(&decode(data, self.fmt), self.channels);
        self.resampler.process(&stereo).chunks_exact(2).map(|f| [to_i16(f[0]), to_i16(f[1])]).collect()
    }
}

const HNS: i64 = 10_000_000;

/// Mic gaps up to this are absorbed (jitter); longer ones are filled with
/// silence so later samples keep their place.
const GAP_FILL_100NS: i64 = 150_000;
/// A jump past this starts the timeline over.
const RESET_100NS: i64 = 20_000_000;
/// At most this much mic audio is held.
const MAX_HELD_100NS: i64 = 50_000_000;
/// How long a system-audio packet waits for the mic to cover its span.
pub const MIC_WAIT_100NS: i64 = 1_000_000;

/// Mic frames laid out by QPC time. Frame `k` (counting frames dropped from
/// the front) plays at `origin + k / AUDIO_RATE`, computed exactly so the
/// layout never drifts from rounding.
#[derive(Debug, Default)]
pub struct MicTimeline {
    origin: i64,
    skipped: i64,
    frames: VecDeque<[i16; 2]>,
}

fn frames_to_100ns(frames: i64) -> i64 {
    frames * HNS / AUDIO_RATE as i64
}

fn round_frames(d100ns: i64) -> i64 {
    (d100ns * AUDIO_RATE as i64 + d100ns.signum() * HNS / 2) / HNS
}

impl MicTimeline {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    pub fn len_frames(&self) -> usize {
        self.frames.len()
    }

    /// QPC time just past the last held frame.
    pub fn end(&self) -> Option<i64> {
        (!self.frames.is_empty()).then(|| self.origin + frames_to_100ns(self.skipped + self.frames.len() as i64))
    }

    /// Adds frames captured from `qpc` on: overlap with what's held is
    /// trimmed, a short gap is absorbed, a longer one filled with silence.
    pub fn push(&mut self, qpc: i64, frames: &[[i16; 2]]) {
        let mut frames = frames;
        match self.end() {
            None => self.restart(qpc),
            Some(end) => {
                let gap = qpc - end;
                if gap.abs() >= RESET_100NS {
                    self.restart(qpc);
                } else if gap < 0 {
                    let drop = (round_frames(-gap) as usize).min(frames.len());
                    frames = &frames[drop..];
                } else if gap > GAP_FILL_100NS {
                    let n = round_frames(gap) as usize;
                    self.frames.extend(std::iter::repeat_n([0, 0], n));
                }
            }
        }
        self.frames.extend(frames.iter().copied());
        let max = round_frames(MAX_HELD_100NS) as usize;
        if self.frames.len() > max {
            self.drop_front(self.frames.len() - max);
        }
    }

    fn restart(&mut self, qpc: i64) {
        self.frames.clear();
        self.origin = qpc;
        self.skipped = 0;
    }

    fn drop_front(&mut self, n: usize) {
        let n = n.min(self.frames.len());
        self.frames.drain(..n);
        self.skipped += n as i64;
    }

    /// Everything held, oldest first, let go of.
    pub fn take(&mut self) -> Vec<[i16; 2]> {
        let out: Vec<_> = self.frames.iter().copied().collect();
        self.drop_front(out.len());
        out
    }

    /// Adds the mic frames for the span of `pcm` (s16 stereo starting at
    /// `qpc`) into it at `gain`, saturating, then lets go of everything up to
    /// its end.
    pub fn mix_into(&mut self, qpc: i64, pcm: &mut [u8], gain: f32) {
        let n = pcm.len() / AUDIO_BLOCK as usize;
        if self.frames.is_empty() || n == 0 {
            return;
        }
        let first = round_frames(qpc - self.origin) - self.skipped;
        for (k, out) in pcm.chunks_exact_mut(AUDIO_BLOCK as usize).enumerate() {
            let j = first + k as i64;
            if j < 0 {
                continue;
            }
            let Some(m) = self.frames.get(j as usize) else { break };
            for c in 0..2 {
                let s = i16::from_le_bytes([out[c * 2], out[c * 2 + 1]]).saturating_add(scale(m[c], gain));
                out[c * 2..c * 2 + 2].copy_from_slice(&s.to_le_bytes());
            }
        }
        let consumed = first + n as i64;
        if consumed > 0 {
            self.drop_front(consumed as usize);
        }
    }
}

/// Whether a system-audio packet ending at `packet_end` can be mixed and sent
/// on: the mic covers its span, the mic isn't running, or it has waited long
/// enough (the mic stalled; that span goes out without it).
pub fn packet_ready(packet_end: i64, mic_end: Option<i64>, mic_live: bool, now: i64) -> bool {
    !mic_live || mic_end.is_some_and(|e| e >= packet_end) || now - packet_end >= MIC_WAIT_100NS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pcm(frames: &[[i16; 2]]) -> Vec<u8> {
        frames.iter().flat_map(|f| [f[0].to_le_bytes(), f[1].to_le_bytes()]).flatten().collect()
    }

    fn frames_of(pcm: &[u8]) -> Vec<[i16; 2]> {
        pcm.chunks_exact(4).map(|c| [i16::from_le_bytes([c[0], c[1]]), i16::from_le_bytes([c[2], c[3]])]).collect()
    }

    /// QPC time of frame `k` of a stream starting at `t0`.
    fn at(t0: i64, k: i64) -> i64 {
        t0 + frames_to_100ns(k)
    }

    #[test]
    fn decodes_every_format() {
        assert_eq!(decode(&pcm(&[[16384, -32768]]), SampleFormat::I16), vec![0.5, -1.0]);
        // 24-bit: 0x400000 is half scale, 0x800000 is -1.
        assert_eq!(decode(&[0x00, 0x00, 0x40, 0x00, 0x00, 0x80], SampleFormat::I24), vec![0.5, -1.0]);
        assert_eq!(decode(&(i32::MIN / 2).to_le_bytes(), SampleFormat::I32), vec![-0.5]);
        let f: Vec<u8> = [0.25f32, -0.75].iter().flat_map(|x| x.to_le_bytes()).collect();
        assert_eq!(decode(&f, SampleFormat::F32), vec![0.25, -0.75]);
        assert_eq!(decode(&[1, 2, 3], SampleFormat::I16).len(), 1, "partial sample ignored");
        assert_eq!(SampleFormat::from_wave(32, true), Some(SampleFormat::F32));
        assert_eq!(SampleFormat::from_wave(32, false), Some(SampleFormat::I32));
        assert_eq!(SampleFormat::from_wave(8, false), None);
    }

    #[test]
    fn remixes_to_stereo() {
        assert_eq!(to_stereo(&[0.1, 0.2], 1), vec![0.1, 0.1, 0.2, 0.2]);
        assert_eq!(to_stereo(&[0.1, 0.2, 0.3, 0.4], 2), vec![0.1, 0.2, 0.3, 0.4]);
        assert_eq!(to_stereo(&[0.1, 0.2, 0.9, 0.9, 0.3, 0.4, 0.9, 0.9], 4), vec![0.1, 0.2, 0.3, 0.4]);
        assert!(to_stereo(&[0.1], 0).is_empty());
    }

    #[test]
    fn clamps_to_i16() {
        assert_eq!(to_i16(1.5), 32767);
        assert_eq!(to_i16(-1.5), -32768);
        assert_eq!(to_i16(0.5), 16384);
        assert_eq!(to_i16(f32::NAN), 0);
    }

    fn sine(rate: u32, hz: f64, frames: usize) -> Vec<f32> {
        (0..frames).flat_map(|i| {
            let s = (2.0 * std::f64::consts::PI * hz * i as f64 / rate as f64).sin() as f32 * 0.5;
            [s, -s]
        }).collect()
    }

    /// 44.1 kHz and 16 kHz become 48 kHz at the right length and pitch, and
    /// feeding the stream in uneven pieces changes nothing.
    #[test]
    fn resamples_to_48k() {
        for from in [44_100u32, 16_000, 96_000] {
            let input = sine(from, 440.0, from as usize);
            let whole = Resampler::new(from, 48_000).process(&input);
            let frames = whole.len() / 2;
            // Up to one input frame's worth of output waits for the next input.
            let held = (48_000 / from as i64).max(1);
            assert!(frames as i64 <= 48_000 && frames as i64 >= 48_000 - held - 1, "{from}: {frames} frames");
            for (k, f) in whole.chunks_exact(2).enumerate().step_by(97) {
                let want = (2.0 * std::f64::consts::PI * 440.0 * k as f64 / 48_000.0).sin() as f32 * 0.5;
                assert!((f[0] - want).abs() < 0.01, "{from}: frame {k}: {} vs {want}", f[0]);
                assert_eq!(f[1], -f[0]);
            }
            let mut r = Resampler::new(from, 48_000);
            let mut pieces = Vec::new();
            let mut rest = &input[..];
            for n in [1usize, 7, 441, 2, 1000].iter().cycle() {
                if rest.is_empty() {
                    break;
                }
                let take = (n * 2).min(rest.len());
                pieces.extend(r.process(&rest[..take]));
                rest = &rest[take..];
            }
            assert_eq!(pieces.len(), whole.len(), "{from}");
            assert!(pieces.iter().zip(&whole).all(|(a, b)| (a - b).abs() < 1e-5), "{from}");
        }
        let same = Resampler::new(48_000, 48_000).process(&[0.1, 0.2, 0.3]);
        assert_eq!(same, vec![0.1, 0.2]);
    }

    #[test]
    fn converts_mic_formats() {
        let mut pass = MicConverter::new(SampleFormat::I16, 2, 48_000);
        assert!(pass.is_passthrough());
        assert_eq!(pass.convert(&pcm(&[[100, -200], [3, 4]])), vec![[100, -200], [3, 4]]);

        // Mono float at 48k: duplicated to both sides.
        let mut mono = MicConverter::new(SampleFormat::F32, 1, 48_000);
        assert!(!mono.is_passthrough());
        let data: Vec<u8> = [0.5f32, -0.25].iter().flat_map(|x| x.to_le_bytes()).collect();
        assert_eq!(mono.convert(&data), vec![[16384, 16384], [-8192, -8192]]);

        // Mono float at 44.1k: a second of it is a second at 48k.
        let mut slow = MicConverter::new(SampleFormat::F32, 1, 44_100);
        let one_s: Vec<u8> = (0..44_100).flat_map(|_| 0.1f32.to_le_bytes()).collect();
        let out: usize = one_s.chunks(441 * 4).map(|c| slow.convert(c).len()).sum();
        assert!((out as i64 - 48_000).abs() <= 2, "{out}");
    }

    #[test]
    fn mixes_by_time_and_saturates() {
        let t0 = 1_000_000_000;
        let mut tl = MicTimeline::default();
        tl.push(t0, &[[10, 20], [30, 40], [30_000, -30_000], [1, 1]]);
        assert_eq!(tl.end(), Some(at(t0, 4)));

        // A packet starting one frame later picks up the mic from frame 1.
        let mut p = pcm(&[[1, 1], [10_000, -10_000], [5, 5]]);
        tl.mix_into(at(t0, 1), &mut p, 1.0);
        assert_eq!(frames_of(&p), vec![[31, 41], [32_767, -32_768], [6, 6]]);
        assert!(tl.is_empty(), "consumed through the packet's end");

        // A packet before the mic starts is only partly mixed.
        let mut tl = MicTimeline::default();
        tl.push(at(t0, 2), &[[7, 7], [8, 8]]);
        let mut p = pcm(&[[0, 0]; 3]);
        tl.mix_into(t0, &mut p, 1.0);
        assert_eq!(frames_of(&p), vec![[0, 0], [0, 0], [7, 7]]);
        assert_eq!(tl.len_frames(), 1);
        let mut p = pcm(&[[0, 0]; 2]);
        tl.mix_into(at(t0, 3), &mut p, 1.0);
        assert_eq!(frames_of(&p), vec![[8, 8], [0, 0]]);
    }

    /// Mic off (nothing held) leaves system audio exactly as it was.
    #[test]
    fn empty_timeline_leaves_audio_untouched() {
        let mut tl = MicTimeline::default();
        let orig = pcm(&[[123, -456], [7, 8]]);
        let mut p = orig.clone();
        tl.mix_into(5_000_000, &mut p, 1.0);
        assert_eq!(p, orig);
    }

    /// The mic is mixed in at its volume: half, double (clipped), or muted.
    #[test]
    fn mixes_at_volume() {
        assert_eq!(gain_of(100), 1.0);
        assert_eq!(gain_of(50), 0.5);
        assert_eq!(gain_of(999), 2.0, "capped at the slider's top");
        assert_eq!(scale(-32768, 1.0), -32768);
        assert_eq!(scale(20_000, 2.0), 32767);
        assert_eq!(scale(-20_000, 2.0), -32768);
        let t0 = 1_000_000_000;
        for (gain, want) in [(0.5, [[105, -50], [10_000, 0]]), (2.0, [[120, -200], [32_767, 0]]), (0.0, [[100, 0], [0, 0]])] {
            let mut tl = MicTimeline::default();
            tl.push(t0, &[[10, -100], [20_000, 0]]);
            let mut p = pcm(&[[100, 0], [0, 0]]);
            tl.mix_into(t0, &mut p, gain);
            assert_eq!(frames_of(&p), want, "gain {gain}");
        }
    }

    #[test]
    fn meter_reads_peak_in_decibels() {
        assert_eq!(meter_level(&[]), 0.0);
        assert_eq!(meter_level(&[[0, 0]]), 0.0);
        assert_eq!(meter_level(&[[0, -32768]]), 1.0);
        // -6 dBFS is a tenth down the scale; -60 and below read as nothing.
        assert!((meter_level(&[[16384, 3]]) - 0.9).abs() < 0.001);
        assert_eq!(meter_level(&[[30, 30]]), 0.0);
    }

    #[test]
    fn take_empties_the_timeline() {
        let t0 = 10_000_000;
        let mut tl = MicTimeline::default();
        tl.push(t0, &[[1, 1], [2, 2]]);
        assert_eq!(tl.take(), vec![[1, 1], [2, 2]]);
        assert!(tl.is_empty() && tl.take().is_empty());
        tl.push(at(t0, 2), &[[3, 3]]);
        assert_eq!(tl.take(), vec![[3, 3]]);
    }

    #[test]
    fn timeline_trims_overlap_and_fills_gaps() {
        let t0 = 50_000_000;
        let mut tl = MicTimeline::default();
        tl.push(t0, &[[1, 1]; 480]); // 10 ms
        // Overlaps the last 2 frames: those are dropped from the new packet.
        tl.push(at(t0, 478), &[[2, 2], [2, 2], [3, 3]]);
        assert_eq!(tl.len_frames(), 481);
        assert_eq!(tl.end(), Some(at(t0, 481)));
        // A 5 ms gap is jitter: appended straight on.
        tl.push(at(t0, 481 + 240), &[[4, 4]]);
        assert_eq!(tl.len_frames(), 482);
        // A 50 ms gap is filled with silence so the next frame keeps its time.
        let late = at(t0, 482 + 2400);
        tl.push(late, &[[5, 5]]);
        assert_eq!(tl.end(), Some(at(t0, 482 + 2401)));
        let mut p = pcm(&[[0, 0]; 3]);
        tl.mix_into(at(t0, 482 + 2399), &mut p, 1.0);
        assert_eq!(frames_of(&p), vec![[0, 0], [5, 5], [0, 0]]);
        // A jump of seconds (device restarted) starts over.
        tl.push(t0 + 600_000_000, &[[9, 9]]);
        assert_eq!(tl.len_frames(), 1);
        assert_eq!(tl.end(), Some(at(t0 + 600_000_000, 1)));
    }

    /// Frame times are exact however many frames have been let go: a long
    /// run of 10 ms mic packets still lines up sample for sample.
    #[test]
    fn timeline_never_drifts() {
        let t0 = 7_777_777;
        let mut tl = MicTimeline::default();
        let mut k = 0i64;
        for i in 0..6000 {
            let frames: Vec<[i16; 2]> = (0..480).map(|j| [((k + j) % 1000) as i16, 0]).collect();
            tl.push(at(t0, k), &frames);
            k += 480;
            if i % 3 == 2 {
                let start = k - 1440;
                let mut p = pcm(&vec![[0, 0]; 1440]);
                tl.mix_into(at(t0, start), &mut p, 1.0);
                let got = frames_of(&p);
                assert_eq!(got[0][0] as i64, start % 1000, "packet {i}");
                assert_eq!(got[1439][0] as i64, (k - 1) % 1000, "packet {i}");
            }
        }
        assert!(tl.is_empty());
    }

    #[test]
    fn holds_at_most_five_seconds() {
        let mut tl = MicTimeline::default();
        for i in 0..1000 {
            tl.push(at(0, i * 480), &[[1, 1]; 480]);
        }
        assert_eq!(tl.len_frames(), 240_000);
        assert_eq!(tl.end(), Some(at(0, 480_000)));
    }

    #[test]
    fn packets_wait_briefly_for_the_mic() {
        let end = 100_000_000;
        assert!(packet_ready(end, None, false, end), "mic not running: no wait");
        assert!(!packet_ready(end, None, true, end));
        assert!(!packet_ready(end, Some(end - 1), true, end + 10_000));
        assert!(packet_ready(end, Some(end), true, end));
        assert!(packet_ready(end, Some(end - 1), true, end + MIC_WAIT_100NS), "mic stalled: go without it");
    }
}
