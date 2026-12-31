//! Constant-frame-rate pacing. Windows Graphics Capture only delivers a frame when the screen
//! changes, so a static desktop yields a handful of frames per second. A fixed tick clock fixes
//! that: at every tick the encoder gets the newest captured frame, or the previous one again if
//! nothing new arrived (a "duplicate"), so the file is a true constant-rate video, like OBS makes.
//!
//! Ticks sit on an exact grid `base + k / fps` (computed with integer maths, so no drift), and
//! are emitted up to two frame intervals after their time so the closest captured frame is available.

pub const HNS: i64 = 10_000_000;

pub struct Pacer {
    fps: i64,
    delay: i64,
    /// `delay` while capturing is being saved; see `follow`.
    saving_delay: i64,
    saving: bool,
    /// Behind by more than this and we skip ahead instead of emitting a burst of catch-up frames.
    stall: i64,
    base: Option<i64>,
    k: i64,
    /// Ticks that were skipped because we fell more than 4 frames behind (stall, sleep, ...).
    pub skipped: u64,
}

impl Pacer {
    pub fn new(fps: u32) -> Self {
        let fps = fps.max(1) as i64;
        let interval = HNS / fps;
        Pacer { fps, delay: 2 * interval, saving_delay: 2 * interval, saving: false, stall: (4 * interval).max(HNS / 10), base: None, k: 0, skipped: 0 }
    }

    /// Tell the pacer a captured frame (with capture time `pts`) has arrived. The first one
    /// anchors the grid.
    pub fn on_frame(&mut self, pts: i64) {
        if self.base.is_none() {
            self.base = Some(pts);
            self.k = 0;
        }
    }

    /// `Saver` changed its mind.
    pub fn set_saving(&mut self, on: bool) {
        self.saving = on;
    }

    fn delay(&self) -> i64 {
        if self.saving { self.saving_delay } else { self.delay }
    }

    /// While capturing is being saved, Windows takes its next picture some time after it was given a buffer,
    /// always about the same. The buffer is given at the time of a tick, so by moving that, the pictures
    /// arrive when the clip needs them. `pts` is the time of one that was taken.
    pub fn follow(&mut self, pts: i64) {
        let Some(base) = self.base.filter(|_| self.saving) else { return };
        let interval = HNS / self.fps;
        // Mostly "too late" rather than "too early": around the middle between two ticks it could be either, and
        // going back and forth would lead nowhere.
        let k = ((pts - base + interval / 4) as i128 * self.fps as i128).div_euclid(HNS as i128) as i64;
        let late = pts - self.grid(base, k);
        // At least one interval, or pictures would come too late for their tick.
        self.saving_delay -= late / 8;
        if self.saving_delay < interval {
            self.saving_delay += interval;
        } else if self.saving_delay > 2 * interval + interval / 8 {
            self.saving_delay -= interval;
        }
    }

    fn grid(&self, base: i64, k: i64) -> i64 {
        base + (k as i128 * HNS as i128).div_euclid(self.fps as i128) as i64
    }

    /// The timestamp for the next output frame if one is due at `now` (same clock as `pts`).
    /// Call `advance` after actually using it; if the encoder isn't ready just try again later.
    pub fn peek(&mut self, now: i64) -> Option<i64> {
        let base = self.base?;
        let mut t = self.grid(base, self.k);
        let delay = self.delay();
        if now < t + delay {
            return None;
        }
        if now > t + self.stall {
            let due_k = (((now - delay - base) as i128 * self.fps as i128) / HNS as i128) as i64;
            if due_k > self.k {
                self.skipped += (due_k - self.k) as u64;
                self.k = due_k;
                t = self.grid(base, self.k);
            }
        }
        Some(t)
    }

    /// Number of the frame `peek` returned; `time_of` turns it back into its timestamp.
    pub fn index(&self) -> i64 {
        self.k
    }

    pub fn time_of(&self, k: i64) -> i64 {
        self.grid(self.base.unwrap_or(0), k)
    }

    pub fn advance(&mut self) {
        self.k += 1;
    }

    /// How long (100 ns units) until the next tick is due, for sleeping; None before the first frame.
    pub fn wait_hns(&self, now: i64) -> Option<i64> {
        let base = self.base?;
        let due = self.grid(base, self.k) + self.delay();
        Some((due - now).max(0))
    }
}

/// When a captured frame was shown. Windows' own timestamp is the time of a monitor refresh, and not always
/// of the monitor that is recorded: in a full-screen game it can be that of a slower second monitor. Several
/// frames then share a timestamp, and picking the best one for each tick by it repeats some and drops others.
pub struct FrameClock {
    /// Times further apart than this matter.
    tolerance: i64,
    /// The latest timestamp, and when the first frame with it arrived.
    stamp: (i64, i64),
    coarse_until: i64,
    last: i64,
}

impl FrameClock {
    /// How long arrival times are used after timestamps were last seen to be too coarse.
    const COARSE: i64 = 10 * HNS;

    /// Refreshes are announced a little ahead, but not by this much: that is one of a slower monitor.
    const AHEAD: i64 = 6 * HNS / 1000;

    pub fn new(fps: u32) -> Self {
        FrameClock { tolerance: HNS / fps.max(1) as i64 / 4, stamp: (i64::MIN, 0), coarse_until: i64::MIN, last: i64::MIN }
    }

    /// `stamp` is Windows' timestamp of the frame, `now` the time it arrived. Every frame gets a later time
    /// than the one before.
    pub fn time(&mut self, stamp: i64, now: i64) -> i64 {
        if stamp != self.stamp.0 {
            self.stamp = (stamp, now);
        } else if now - self.stamp.1 > self.tolerance {
            self.coarse_until = now + Self::COARSE;
        }
        if stamp - now > Self::AHEAD {
            self.coarse_until = now + Self::COARSE;
        }
        // Timestamps are steadier than arrival times, so they are preferred.
        let time = if now < self.coarse_until { now } else { stamp };
        self.last = time.max(self.last.saturating_add(1));
        self.last
    }
}

/// Lets as many frames through as the clip needs, on the same grid as `Pacer`, so that a 144 Hz monitor
/// yields an even 60 fps.
pub struct Limiter {
    fps: i64,
    base: Option<i64>,
    k: i64,
}

impl Limiter {
    pub fn new(fps: u32) -> Self {
        Limiter { fps: fps.max(1) as i64, base: None, k: 0 }
    }

    pub fn accept(&mut self, pts: i64) -> bool {
        let base = *self.base.get_or_insert(pts);
        let due = |k: i64| base + (k as i128 * HNS as i128).div_euclid(self.fps as i128) as i64;
        if pts + HNS / self.fps / 8 < due(self.k) {
            return false;
        }
        self.k += 1;
        if pts >= due(self.k) {
            self.k = ((pts - base) as i128 * self.fps as i128).div_euclid(HNS as i128) as i64 + 1;
        }
        true
    }
}

/// Decides when Windows may capture only what the clip needs (see `capture::Gate`). That is for games that
/// run much faster than the clip. When the graphics card is too busy to capture in time, the clip is better
/// off with every frame it can get.
pub struct Saver {
    fps: u32,
    on: bool,
    /// Beginning of the current second, frames that arrived and frames that had to be repeated in it.
    second: (i64, u32, u32),
    /// When it was switched on or, while it is off, may be again.
    since: i64,
    wait: i64,
}

impl Saver {
    /// After it was switched on, the clock needs a moment to adapt.
    const SETTLE: i64 = HNS;
    const WAIT: i64 = 5 * HNS;
    const LONGEST_WAIT: i64 = 160 * HNS;

    pub fn new(fps: u32) -> Self {
        Saver { fps, on: false, second: (0, 0, 0), since: i64::MIN, wait: Self::WAIT }
    }

    /// Call it for every frame of the clip: did it repeat the one before, and how many have arrived in all?
    pub fn tick(&mut self, now: i64, repeated: bool, arrived: u32) -> bool {
        let (began, before, ref mut repeats) = self.second;
        // What is repeated while the clock still adapts says nothing.
        if !self.on || now - self.since > Self::SETTLE {
            *repeats += repeated as u32;
        }
        let repeats = *repeats;
        if self.on && repeats >= 3 {
            // It didn't work for long? Then wait longer before trying again.
            self.wait = if now - self.since > 6 * self.wait { Self::WAIT } else { (self.wait * 2).min(Self::LONGEST_WAIT) };
            self.on = false;
            self.since = now + self.wait;
            self.second = (now, arrived, 0);
        } else if now - began >= HNS {
            let rate = arrived.wrapping_sub(before) as i64 * HNS / (now - began);
            if !self.on && now >= self.since && repeats == 0 && rate * 10 >= self.fps as i64 * 22 {
                self.on = true;
                self.since = now;
            }
            self.second = (now, arrived, 0);
        }
        self.on
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn good_timestamps_are_used_as_they_are() {
        // 360 Hz refreshes, announced 3 ms ahead; now and then two frames share one
        let mut c = FrameClock::new(60);
        let mut last = 0;
        for n in 1..5000i64 {
            let now = n * 33_333;
            let stamp = (now / 27_778 + 1) * 27_778;
            let t = c.time(stamp, now);
            assert!(t > last && t - stamp <= 1, "{t} instead of {stamp}");
            last = t;
        }
    }

    #[test]
    fn stamps_far_in_the_future_are_those_of_a_slower_monitor() {
        // one frame per tick of the clip, so no two share a timestamp of the 75 Hz monitor
        let mut c = FrameClock::new(60);
        let mut last = 0;
        for n in 1..600i64 {
            let now = n * 166_667;
            let t = c.time((now / 133_333 + 1) * 133_333, now);
            if n > 10 {
                assert!((t - last - 166_667).abs() <= 1, "frame {n}");
            }
            last = t;
        }
    }

    /// Windows takes its next picture `lag` after it got a buffer, as soon as the game shows a frame.
    #[test]
    fn saving_finds_the_right_moment_whatever_the_lag() {
        for fps in [30u32, 60, 120] {
            let interval = HNS / fps as i64;
            for lag in (0..40).map(|n| n * interval / 20) {
                let game = 33_333; // 300 fps
                let mut p = Pacer::new(fps);
                p.on_frame(0);
                p.set_saving(true);
                let (mut now, mut frames, mut off) = (0, 0, 0);
                while frames < 300 {
                    now += p.wait_hns(now).unwrap();
                    while p.peek(now).is_some() {
                        let shown = ((now + lag) / game + 1) * game;
                        p.follow(shown);
                        frames += 1;
                        let k = (shown + interval / 2) / interval;
                        if frames > 100 {
                            off = off.max((shown - p.time_of(k)).abs());
                        }
                        p.advance();
                    }
                }
                assert!(off < game, "{fps} fps, lag {lag}: {off} off");
            }
        }
    }

    #[test]
    fn capturing_is_saved_only_where_it_works() {
        let interval = HNS / 60;
        // (frames per second of the game, repeats per second while saving) for so many seconds
        let run = |s: &mut Saver, from: i64, seconds: i64, game: u32, bad: i64| {
            let mut on = 0;
            for n in from * 60..(from + seconds) * 60 {
                let repeated = on > 0 && bad > 0 && n % (60 / bad) == 0;
                on += s.tick(n * interval, repeated, (n * game as i64 / 60) as u32) as i64;
            }
            on as f64 / (seconds * 60) as f64
        };
        assert_eq!(run(&mut Saver::new(60), 0, 60, 60, 0), 0.0, "nothing to save");
        assert_eq!(run(&mut Saver::new(60), 0, 60, 120, 0), 0.0, "not worth it");
        assert!(run(&mut Saver::new(60), 0, 60, 300, 0) > 0.95);
        let mut s = Saver::new(60);
        assert!(run(&mut s, 0, 300, 300, 6) < 0.05, "gives up, and tries less and less often");
        assert!(run(&mut s, 300, 600, 300, 0) > 0.7, "but not for good");
    }

    #[test]
    fn repeats_while_the_clock_adapts_are_forgiven() {
        let interval = HNS / 60;
        let (mut s, mut began, mut on) = (Saver::new(60), None, 0);
        for n in 0..60 * 60 {
            let bad = began.is_some_and(|b| n - b < 40);
            if s.tick(n * interval, bad, (n * 4) as u32) {
                began.get_or_insert(n);
                on += 1;
            }
        }
        assert!(on > 58 * 60, "{on}");
    }

    #[test]
    fn the_limiter_stays_on_the_grid_of_the_pacer() {
        for fps in [30, 60, 120] {
            let (mut l, mut p) = (Limiter::new(fps), Pacer::new(fps));
            p.on_frame(77);
            for k in 0..fps as i64 * 7200 {
                assert!(k == 0 || !l.accept(p.time_of(k) - HNS / fps as i64 / 6), "{fps} fps, frame {k}: too early");
                assert!(l.accept(p.time_of(k)), "{fps} fps, frame {k}");
            }
        }
        // frames that are missing don't make the next ones come faster
        let mut l = Limiter::new(60);
        assert!(l.accept(0) && l.accept(1_000_000) && !l.accept(1_100_000) && l.accept(1_166_667));
    }

    /// Run the pacer against a clock that moves in 1 ms steps; frames arrive per `arrivals`.
    fn simulate(fps: u32, secs: i64, arrivals: impl Fn(i64) -> bool) -> (Vec<i64>, Pacer) {
        let mut p = Pacer::new(fps);
        let mut out = Vec::new();
        let t0 = 5_000_000_000i64;
        for ms in 0..secs * 1000 {
            let now = t0 + ms * 10_000;
            if arrivals(ms) {
                p.on_frame(now);
            }
            while let Some(t) = p.peek(now) {
                out.push(t);
                p.advance();
            }
        }
        (out, p)
    }

    fn assert_even(ts: &[i64], fps: i64) {
        for w in ts.windows(2) {
            let d = w[1] - w[0];
            let nominal = HNS / fps;
            assert!((d - nominal).abs() <= 1, "gap {d} vs {nominal}");
        }
    }

    #[test]
    fn static_screen_still_gets_the_full_frame_rate() {
        // one single frame, then nothing for 10 s (an idle desktop)
        let (ts, _) = simulate(60, 10, |ms| ms == 0);
        assert!((ts.len() as i64 - 598).abs() <= 1, "{} frames", ts.len());
        assert_even(&ts, 60);
    }

    #[test]
    fn busy_source_is_paced_down_to_the_target() {
        // 144 Hz source (roughly) feeding a 60 fps recording
        let (ts, _) = simulate(60, 10, |ms| ms % 7 == 0);
        assert!((ts.len() as i64 - 598).abs() <= 1, "{} frames", ts.len());
        assert_even(&ts, 60);
        let (ts, _) = simulate(120, 10, |ms| ms % 4 == 0);
        assert!((ts.len() as i64 - 1198).abs() <= 1, "{} frames", ts.len());
        assert_even(&ts, 120);
    }

    #[test]
    fn no_drift_over_ten_minutes() {
        let mut p = Pacer::new(60);
        p.on_frame(1_000_000);
        let now = 1_000_000 + 600 * HNS + HNS;
        let mut last = 0;
        let mut n = 0;
        // walk the clock forward in big steps; every tick must still land exactly on the grid
        let mut clock = 1_000_000;
        while clock < now {
            clock += 50_000; // 5 ms steps, like a real thread waking up
            while let Some(t) = p.peek(clock) {
                let m = ((t - 1_000_000) as i128 * 60) % HNS as i128;
                assert!(m == 0 || m > HNS as i128 - 60, "off-grid {t}");
                last = t;
                n += 1;
                p.advance();
            }
        }
        assert!(n > 35_000 && n < 36_100, "{n}");
        assert!(last - 1_000_000 >= 599 * HNS);
    }

    #[test]
    fn a_long_stall_skips_ahead_instead_of_bursting() {
        let mut p = Pacer::new(60);
        p.on_frame(0);
        assert!(p.peek(1_000_000).is_some()); // first tick due
        p.advance();
        // a short hiccup (60 ms) is absorbed by catching up, no skipped ticks
        let mut q = Pacer::new(60);
        q.on_frame(0);
        q.peek(1_000_000);
        q.advance();
        assert!(q.peek(600_000).is_some() && q.skipped == 0);
        // the thread then gets no CPU for 5 seconds
        let t = p.peek(5 * HNS).unwrap();
        assert!(p.skipped > 250, "skipped {}", p.skipped);
        assert!(t > 5 * HNS - HNS / 10, "resumed at {t}");
        p.advance();
        assert!(p.peek(5 * HNS).is_none()); // no burst of catch-up frames
    }

    #[test]
    fn nothing_before_the_first_frame_and_wait_hints() {
        let mut p = Pacer::new(60);
        assert!(p.peek(123).is_none());
        assert!(p.wait_hns(123).is_none());
        p.on_frame(1_000_000_000);
        // First tick waits two frame intervals for a captured frame near its timestamp.
        assert!(p.peek(1_000_000_000).is_none());
        let w = p.wait_hns(1_000_000_000).unwrap();
        assert!((330_000..=340_000).contains(&w), "{w}");
        assert!(p.peek(1_000_000_000 + 340_000).is_some());
    }
}
