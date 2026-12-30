//! Rolling buffer of *encoded* packets. Nothing here touches raw frames, so RAM use
//! is just bitrate x time.

use bytes::Bytes;
use std::collections::VecDeque;

/// Timestamps are 100 ns units (Media Foundation / QPC style).
pub const HNS: i64 = 10_000_000;

#[derive(Clone, Debug)]
pub struct Packet {
    pub pts: i64,
    /// Decode order; differs from `pts` when the encoder uses B-frames.
    pub dts: i64,
    /// In the unit of the stream: frames for video, samples for audio.
    pub duration: i64,
    /// Exactly what the encoder produced for one frame.
    pub data: Bytes,
    pub key: bool,
}

struct Gop {
    start: i64,
    bytes: usize,
    packets: Vec<Packet>,
}

pub struct VideoRing {
    gops: VecDeque<Gop>,
    window: i64,
    bytes: usize,
    /// Quality-based rate control has no predictable size, so RAM use needs its own limit.
    max_bytes: usize,
}

impl VideoRing {
    pub fn new(window_secs: u32, max_bytes: usize) -> Self {
        VideoRing { gops: VecDeque::new(), window: window_secs as i64 * HNS, bytes: 0, max_bytes }
    }

    pub fn set_limits(&mut self, window_secs: u32, max_bytes: usize) {
        self.window = window_secs as i64 * HNS;
        self.max_bytes = max_bytes;
        self.trim();
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    /// How much footage is in the buffer.
    pub fn seconds(&self) -> f64 {
        match (self.gops.front(), self.newest_pts()) {
            (Some(g), Some(newest)) => (newest - g.start) as f64 / HNS as f64,
            _ => 0.0,
        }
    }

    pub fn push(&mut self, p: Packet) {
        let len = p.data.len();
        if p.key {
            self.gops.push_back(Gop { start: p.pts, bytes: len, packets: vec![p] });
        } else if let Some(g) = self.gops.back_mut() {
            g.bytes += len;
            g.packets.push(p);
        } else {
            return; // a delta frame with no keyframe before it is useless
        }
        self.bytes += len;
        self.trim();
    }

    pub fn newest_pts(&self) -> Option<i64> {
        self.gops.back().and_then(|g| g.packets.last()).map(|p| p.pts)
    }

    fn trim(&mut self) {
        let Some(newest) = self.newest_pts() else { return };
        // The second GOP alone already covers the whole window, so the first is dead weight. Over the memory
        // limit the oldest footage goes too, but never the only GOP.
        while self.gops.len() >= 2 && (self.gops[1].start <= newest - self.window || self.bytes > self.max_bytes) {
            if let Some(g) = self.gops.pop_front() {
                self.bytes -= g.bytes;
            }
        }
    }

    /// The packets for a save: starts on a keyframe and covers at least `secs`
    /// seconds (or everything we have if the buffer is shorter).
    pub fn snapshot(&self, secs: u32) -> Vec<Packet> {
        let Some(newest) = self.newest_pts() else { return Vec::new() };
        let want_start = newest - secs as i64 * HNS;
        let mut first = 0;
        for (i, g) in self.gops.iter().enumerate() {
            if g.start <= want_start {
                first = i;
            } else {
                break;
            }
        }
        self.gops.iter().skip(first).flat_map(|g| g.packets.iter().cloned()).collect()
    }
}

pub struct AudioRing {
    packets: VecDeque<Packet>,
    window: i64,
    /// Extra time kept so a save can always line up with the keyframe the video starts on.
    slack: i64,
}

impl AudioRing {
    pub fn new(window_secs: u32, slack_secs: u32) -> Self {
        AudioRing { packets: VecDeque::new(), window: window_secs as i64 * HNS, slack: slack_secs as i64 * HNS }
    }

    pub fn set_window(&mut self, window_secs: u32) {
        self.window = window_secs as i64 * HNS;
        self.trim();
    }

    pub fn push(&mut self, p: Packet) {
        self.packets.push_back(p);
        self.trim();
    }

    pub fn clear(&mut self) {
        self.packets.clear();
    }

    pub fn bytes(&self) -> usize {
        self.packets.iter().map(|p| p.data.len()).sum()
    }

    fn trim(&mut self) {
        let Some(newest) = self.packets.back().map(|p| p.pts) else { return };
        while let Some(front) = self.packets.front() {
            if newest - front.pts > self.window + self.slack {
                self.packets.pop_front();
            } else {
                break;
            }
        }
    }

    pub fn snapshot_from(&self, start_pts: i64) -> Vec<Packet> {
        self.packets.iter().filter(|p| p.pts >= start_pts).cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pkt(sec: f64, key: bool) -> Packet {
        Packet { pts: (sec * HNS as f64) as i64, dts: 0, duration: 1, data: Bytes::from(vec![0u8; 1000]), key }
    }

    /// 60 fps, keyframe every 2 s, for `secs` seconds.
    fn fill(ring: &mut VideoRing, secs: u32) {
        for i in 0..(secs * 60) {
            ring.push(pkt(i as f64 / 60.0, i % 120 == 0));
        }
    }

    #[test]
    fn keeps_about_the_window_and_starts_on_a_keyframe() {
        let mut r = VideoRing::new(10, usize::MAX);
        fill(&mut r, 60);
        let snap = r.snapshot(10);
        assert!(snap[0].key);
        let span = (snap.last().unwrap().pts - snap[0].pts) as f64 / HNS as f64;
        assert!(span >= 10.0 - 1e-6 && span < 12.1, "span {span}");
        // memory is bounded: ~ (10 s + one 2 s GOP) of 60 fps
        assert!(r.bytes() <= 1000 * 60 * 13, "bytes {}", r.bytes());
        assert!((r.seconds() - span).abs() < 2.1, "{} s buffered", r.seconds());
    }

    #[test]
    fn short_buffer_returns_everything() {
        let mut r = VideoRing::new(60, usize::MAX);
        fill(&mut r, 5);
        assert_eq!(r.snapshot(60).len(), 300);
    }

    #[test]
    fn snapshot_can_be_shorter_than_buffer() {
        let mut r = VideoRing::new(30, usize::MAX);
        fill(&mut r, 40);
        let snap = r.snapshot(10);
        let span = (snap.last().unwrap().pts - snap[0].pts) as f64 / HNS as f64;
        assert!(span >= 10.0 - 1e-6 && span < 12.1, "span {span}");
    }

    #[test]
    fn leading_delta_frames_are_ignored_and_window_can_shrink() {
        let mut r = VideoRing::new(30, usize::MAX);
        r.push(pkt(0.0, false));
        assert!(r.snapshot(30).is_empty());
        fill(&mut r, 60);
        r.set_limits(5, usize::MAX);
        assert!(r.snapshot(5)[0].key);
        assert!(r.bytes() <= 1000 * 60 * 8);
    }

    #[test]
    fn memory_limit_drops_the_oldest_footage_but_keeps_a_usable_clip() {
        let mut r = VideoRing::new(60, 500_000); // 60 s wanted, room for about 8 s
        fill(&mut r, 60);
        assert!(r.bytes() <= 500_000, "bytes {}", r.bytes());
        let snap = r.snapshot(60);
        assert!(snap[0].key);
        let span = (snap.last().unwrap().pts - snap[0].pts) as f64 / HNS as f64;
        assert!(span > 5.0 && span < 9.0, "span {span}");
        r.set_limits(60, 1); // absurdly small: the newest GOP still survives
        assert!(r.snapshot(60)[0].key);
    }

    #[test]
    fn audio_ring_trims_and_snapshots() {
        let mut a = AudioRing::new(10, 6);
        for i in 0..(60 * 47) {
            a.push(pkt(i as f64 * 1024.0 / 48000.0, true));
        }
        let from = a.snapshot_from(50 * HNS);
        assert!(from.iter().all(|p| p.pts >= 50 * HNS));
        assert!(a.packets.len() < 47 * 17); // trimmed to ~16 s
    }
}
