//! Clock-driven mixing of the desktop-audio lane and the microphone lane into one 48 kHz
//! stereo float stream, or two in step with each other. Platform independent (and unit tested), the WASAPI glue lives in audio.rs.
//!
//! Each lane is a sparse timeline of stereo samples. Packets are placed at their
//! capture timestamp, anything missing is silence, and the mixer emits fixed 1024-frame
//! chunks once the wall clock says every source has had time to deliver.

use std::collections::VecDeque;

pub const RATE: i64 = 48_000;
pub const CHUNK: i64 = 1024;
/// Timestamps closer than this to "where the last packet ended" count as contiguous.
const TOLERANCE: i64 = RATE / 50; // 20 ms

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Src {
    Desktop,
    Mic,
}

#[derive(Default)]
pub struct Lane {
    buf: VecDeque<f32>, // interleaved L,R; buf[0] is frame `origin`
    origin: i64,
    expected: Option<i64>,
}

impl Lane {
    fn place(&mut self, ts_frame: i64, frames: usize, data: Option<&[f32]>) {
        let pos = match self.expected {
            Some(e) if (ts_frame - e).abs() <= TOLERANCE => e,
            _ => ts_frame,
        };
        self.expected = Some(pos + frames as i64);
        let Some(d) = data else { return }; // silent packet: the hole stays zero
        let frames = frames.min(d.len() / 2);
        let skip = (self.origin - pos).clamp(0, frames as i64) as usize; // part that is already in the past
        if skip >= frames {
            return;
        }
        let rel = (pos + skip as i64 - self.origin) as usize;
        let need = (rel + frames - skip) * 2;
        if self.buf.len() < need {
            self.buf.resize(need, 0.0);
        }
        for i in 0..(frames - skip) * 2 {
            self.buf[rel * 2 + i] = d[skip * 2 + i];
        }
    }

    fn pop(&mut self, frames: usize) -> Vec<f32> {
        let mut out = Vec::with_capacity(frames * 2);
        for _ in 0..frames * 2 {
            out.push(self.buf.pop_front().unwrap_or(0.0));
        }
        self.origin += frames as i64;
        out
    }

    fn skip_to(&mut self, frame: i64) {
        let n = (frame - self.origin).max(0) as usize;
        let drop = (n * 2).min(self.buf.len());
        self.buf.drain(..drop);
        self.origin = self.origin.max(frame);
    }
}

pub struct Mixer {
    desktop: Lane,
    mic: Lane,
    out_pos: i64,
    /// Linear gain applied to the microphone only (1.0 = untouched).
    mic_gain: f32,
}

impl Default for Mixer {
    fn default() -> Self {
        Mixer { desktop: Lane::default(), mic: Lane::default(), out_pos: 0, mic_gain: 1.0 }
    }
}

/// Where the soft limiter starts to bend a boosted microphone signal (fraction of full scale).
const KNEE: f32 = 0.6;

/// Scale one microphone sample. At 1.0 the sample passes through bit-exact; when boosted
/// (> 1.0) loud peaks are rounded off smoothly toward full scale instead of hard-clipping,
/// which sounds far better when you shout into a boosted mic.
fn boost(v: f32, gain: f32) -> f32 {
    if gain == 1.0 {
        return v;
    }
    let v = v * gain;
    let a = v.abs();
    if gain > 1.0 && a > KNEE {
        v.signum() * (KNEE + (1.0 - KNEE) * ((a - KNEE) / (1.0 - KNEE)).tanh())
    } else {
        v
    }
}

impl Mixer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Microphone gain as a linear factor (1.0 = 100 %). Takes effect from the next chunk.
    pub fn set_mic_gain(&mut self, gain: f32) {
        self.mic_gain = gain.clamp(0.0, 8.0);
    }

    pub fn out_pos(&self) -> i64 {
        self.out_pos
    }

    /// `ts_frame` is the packet's capture time in frames since the session base.
    /// `data` = None means the device flagged the packet as silent.
    pub fn push(&mut self, src: Src, ts_frame: i64, frames: usize, data: Option<&[f32]>) {
        match src {
            Src::Desktop => self.desktop.place(ts_frame, frames, data),
            Src::Mic => self.mic.place(ts_frame, frames, data),
        }
    }

    /// The next 1024 frames (interleaved, within -1.0..=1.0) if the clock has reached them.
    pub fn next_chunk(&mut self, target: i64) -> Option<(i64, Vec<f32>)> {
        let (start, a, b) = self.pop(target)?;
        Some((start, a.iter().zip(&b).map(|(x, y)| (x + y).clamp(-1.0, 1.0)).collect()))
    }

    /// Like `next_chunk`, but desktop and microphone stay apart: (start, desktop, microphone).
    pub fn next_separate(&mut self, target: i64) -> Option<(i64, Vec<f32>, Vec<f32>)> {
        let (start, mut a, mut b) = self.pop(target)?;
        for v in a.iter_mut().chain(&mut b) {
            *v = v.clamp(-1.0, 1.0);
        }
        Some((start, a, b))
    }

    /// The next chunk of both lanes, with the microphone gain applied.
    fn pop(&mut self, target: i64) -> Option<(i64, Vec<f32>, Vec<f32>)> {
        if self.out_pos + CHUNK > target {
            return None;
        }
        let a = self.desktop.pop(CHUNK as usize);
        let mut b = self.mic.pop(CHUNK as usize);
        for v in &mut b {
            *v = boost(*v, self.mic_gain);
        }
        let start = self.out_pos;
        self.out_pos += CHUNK;
        Some((start, a, b))
    }

    /// Jump the output position forward (after a long stall such as system sleep).
    pub fn skip_to(&mut self, frame: i64) {
        if frame > self.out_pos {
            self.out_pos = frame;
        }
        self.desktop.skip_to(frame);
        self.mic.skip_to(frame);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tests think in 16-bit sample values.
    fn f(v: i16) -> f32 {
        v as f32 / 32768.0
    }

    fn samples(mixed: &[f32]) -> Vec<i16> {
        mixed.iter().map(|v| (v * 32768.0).round() as i16).collect()
    }

    fn boost16(v: i16, gain: f32) -> i32 {
        (boost(f(v), gain) * 32768.0).round() as i32
    }

    fn feed(m: &mut Mixer, src: Src, from: i64, frames: usize, value: i16) {
        let data = vec![f(value); frames * 2];
        m.push(src, from, frames, Some(&data));
    }

    #[test]
    fn desktop_and_mic_are_summed() {
        let mut m = Mixer::new();
        feed(&mut m, Src::Desktop, 0, 1024, 1000);
        feed(&mut m, Src::Mic, 0, 1024, 500);
        let (start, bytes) = m.next_chunk(5000).unwrap();
        assert_eq!(start, 0);
        assert_eq!(bytes.len(), 1024 * 2);
        assert!(samples(&bytes).iter().all(|&s| s == 1500));
    }

    #[test]
    fn separate_tracks_do_not_leak_into_each_other() {
        let mut m = Mixer::new();
        m.set_mic_gain(2.0);
        feed(&mut m, Src::Desktop, 0, 2048, 1000);
        feed(&mut m, Src::Mic, 0, 1024, 500);
        assert!(m.next_separate(1023).is_none());
        let (start, desktop, mic) = m.next_separate(1 << 20).unwrap();
        assert_eq!((start, desktop.len(), mic.len()), (0, 2048, 2048));
        assert!(samples(&desktop).iter().all(|&s| s == 1000));
        assert!(samples(&mic).iter().all(|&s| s == 1000)); // 500 x 2
        // the microphone stops delivering: its track goes on as silence, in step with the other
        let (start, desktop, mic) = m.next_separate(1 << 20).unwrap();
        assert_eq!((start, desktop.len(), mic.len()), (1024, 2048, 2048));
        assert!(samples(&desktop).iter().all(|&s| s == 1000));
        assert!(samples(&mic).iter().all(|&s| s == 0));
    }

    #[test]
    fn waits_for_the_clock_and_missing_source_is_silence() {
        let mut m = Mixer::new();
        feed(&mut m, Src::Mic, 0, 1024, 700);
        assert!(m.next_chunk(1000).is_none()); // clock hasn't reached the end of the chunk
        let (_, bytes) = m.next_chunk(1024).unwrap();
        assert!(samples(&bytes).iter().all(|&s| s == 700)); // desktop idle = silence
        // nothing more until the clock moves
        assert!(m.next_chunk(1024 + 1023).is_none());
        let (s2, b2) = m.next_chunk(1024 + 1024).unwrap();
        assert_eq!(s2, 1024);
        assert!(samples(&b2).iter().all(|&s| s == 0));
    }

    #[test]
    fn gaps_between_packets_become_silence() {
        let mut m = Mixer::new();
        feed(&mut m, Src::Desktop, 0, 480, 300);
        feed(&mut m, Src::Desktop, 2000, 480, 300); // 1520 frames of nothing in between
        let mut all = Vec::new();
        for _ in 0..3 {
            all.extend(samples(&m.next_chunk(1 << 20).unwrap().1));
        }
        assert!(all[..480 * 2].iter().all(|&s| s == 300));
        assert!(all[480 * 2..2000 * 2].iter().all(|&s| s == 0));
        assert!(all[2000 * 2..2480 * 2].iter().all(|&s| s == 300));
    }

    #[test]
    fn slightly_off_timestamps_stay_contiguous() {
        let mut m = Mixer::new();
        feed(&mut m, Src::Desktop, 0, 480, 100);
        feed(&mut m, Src::Desktop, 483, 480, 100); // 3 frames of timestamp jitter
        feed(&mut m, Src::Desktop, 958, 66, 100); // and the other way
        let (_, c) = m.next_chunk(1 << 20).unwrap();
        // 480 + 480 + 66 = 1026 frames of data, laid back to back with no hole
        assert!(samples(&c).iter().all(|&s| s == 100));
    }

    #[test]
    fn late_data_for_emitted_audio_is_dropped_not_misplaced() {
        let mut m = Mixer::new();
        let _ = m.next_chunk(1024).unwrap(); // chunk 0 emitted (silence)
        // a packet that straddles the emitted boundary: only its tail (frames >= 1024) counts
        feed(&mut m, Src::Mic, 1000, 100, 900);
        let (start, c) = m.next_chunk(1 << 20).unwrap();
        assert_eq!(start, 1024);
        let s = samples(&c);
        assert!(s[..(1100 - 1024) * 2].iter().all(|&v| v == 900));
        assert!(s[(1100 - 1024) * 2..].iter().all(|&v| v == 0));
    }

    #[test]
    fn mixing_saturates_instead_of_wrapping() {
        let mut m = Mixer::new();
        feed(&mut m, Src::Desktop, 0, 1024, 30000);
        feed(&mut m, Src::Mic, 0, 1024, 30000);
        feed(&mut m, Src::Desktop, 1024, 1024, -30000);
        feed(&mut m, Src::Mic, 1024, 1024, -30000);
        let (_, a) = m.next_chunk(1 << 20).unwrap();
        let (_, b) = m.next_chunk(1 << 20).unwrap();
        assert!(samples(&a).iter().all(|&s| s == i16::MAX));
        assert!(samples(&b).iter().all(|&s| s == i16::MIN));
    }

    #[test]
    fn silent_packets_and_skipping_work_and_memory_is_bounded() {
        let mut m = Mixer::new();
        m.push(Src::Desktop, 0, 1024, None);
        let (_, c) = m.next_chunk(1024).unwrap();
        assert!(samples(&c).iter().all(|&s| s == 0));
        // a long stall: jump ahead, old data disappears
        feed(&mut m, Src::Desktop, 2000, 480, 5);
        m.skip_to(10 * RATE);
        assert_eq!(m.out_pos(), 10 * RATE);
        feed(&mut m, Src::Desktop, 10 * RATE, 1024, 8);
        let (s, c) = m.next_chunk(i64::MAX / 4).unwrap();
        assert_eq!(s, 10 * RATE);
        assert!(samples(&c).iter().all(|&v| v == 8));
        // run for a minute of audio; the internal buffers must not grow
        let mut t = 11 * RATE;
        for _ in 0..(60 * RATE / 480) {
            feed(&mut m, Src::Desktop, t, 480, 1);
            feed(&mut m, Src::Mic, t, 480, 1);
            t += 480;
            while m.next_chunk(t).is_some() {}
        }
        assert!(m.desktop.buf.len() < 4096 && m.mic.buf.len() < 4096);
    }

    #[test]
    fn mic_gain_scales_only_the_microphone() {
        let mut m = Mixer::new();
        m.set_mic_gain(2.0);
        m.push(Src::Desktop, 0, 1024, Some(&vec![f(1000); 2048]));
        m.push(Src::Mic, 0, 1024, Some(&vec![f(500); 2048]));
        let (_, c) = m.next_chunk(1 << 20).unwrap();
        assert!(samples(&c).iter().all(|&s| s == 2000)); // 1000 desktop + 500 x 2 mic

        // 100 % must be bit-exact, 50 % halves
        assert_eq!(boost16(1234, 1.0), 1234);
        assert_eq!(boost16(-1234, 1.0), -1234);
        assert_eq!(boost16(1000, 0.5), 500);
        assert_eq!(boost16(1000, 0.0), 0);
    }

    #[test]
    fn boosted_peaks_round_off_instead_of_clipping() {
        // below the knee a boost is plain multiplication
        assert_eq!(boost16(10_000, 2.0), 20_000);
        // far above it the output approaches, but never exceeds, full scale
        let loud = boost16(30_000, 4.0);
        assert!(loud > 30_000 && loud <= 32_768, "{loud}");
        assert!((boost16(-30_000, 4.0) + loud).abs() <= 1); // symmetric (i16 has one more negative value)
        // monotonic: louder in -> never quieter out
        let mut prev = 0;
        for s in (0..=32_767).step_by(256) {
            let o = boost16(s as i16, 3.0);
            assert!(o >= prev);
            prev = o;
        }
    }
}
