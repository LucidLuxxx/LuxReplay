//! The figures of the overlay: what the helper (sensors/Sensors.cs) measures, as averages over the last seconds in the
//! game. Without any Windows in it, so that it can be tested.

use std::collections::{HashMap, VecDeque};

/// One second of the PC, or the average of many.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pc {
    /// Percent: the 3D part of the graphics card (D3D), and its video encoder.
    pub gpu: Option<f64>,
    pub encoder: Option<f64>,
    pub gpu_temperature: Option<f64>,
    pub gpu_watts: Option<f64>,
    /// GB
    pub vram: Option<f64>,
    pub vram_total: Option<f64>,
    pub cpu: Option<f64>,
    pub cpu_temperature: Option<f64>,
    pub cpu_watts: Option<f64>,
    pub ram: Option<f64>,
    pub ram_total: Option<f64>,
    /// LuxReplay itself: MB and percent of the processor.
    pub own_mb: Option<f64>,
    pub own_cpu: Option<f64>,
}

const PC_FIELDS: usize = 13;

impl Pc {
    fn fields(&mut self) -> [&mut Option<f64>; PC_FIELDS] {
        [
            &mut self.gpu, &mut self.encoder, &mut self.gpu_temperature, &mut self.gpu_watts, &mut self.vram, &mut self.vram_total, &mut self.cpu,
            &mut self.cpu_temperature, &mut self.cpu_watts, &mut self.ram, &mut self.ram_total, &mut self.own_mb, &mut self.own_cpu,
        ]
    }
}

/// What the recorder says once a second.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Recording {
    pub frames: f64,
    /// Frames that are missing in the replay, as the graphics card or the encoder had no time for them.
    pub lost: f64,
    pub mbps: Option<f64>,
}

/// Collects the helper's lines until a second is complete.
#[derive(Default)]
pub struct Reader {
    sensors: Vec<(String, String, String, String, f64)>,
    own: Option<(f64, f64)>,
    /// For each process and swap chain, the milliseconds between its frames.
    frames: HashMap<(u32, String), Vec<f32>>,
    /// The window of the game, as of the last complete second, and its frames that `fresh` hasn't handed out yet.
    main: Option<(u32, String)>,
    fresh: Vec<f32>,
    pub no_frames: Option<String>,
    pub no_sensors: Option<String>,
}

impl Reader {
    /// True at the end of a second.
    pub fn line(&mut self, line: &str) -> bool {
        let parts: Vec<&str> = line.split('\t').collect();
        match parts[..] {
            ["F", process, chain, ms] => {
                if let (Ok(process), Ok(ms)) = (process.parse(), ms.parse::<f32>()) {
                    if ms > 0.0 && ms.is_finite() {
                        if self.main.as_ref().is_some_and(|m| m.0 == process && m.1 == chain) {
                            self.fresh.push(ms);
                        }
                        self.frames.entry((process, chain.into())).or_default().push(ms);
                    }
                }
            }
            ["V", hardware, name, kind, sensor, value] => {
                if let Ok(v) = value.parse() {
                    self.sensors.push((hardware.into(), name.into(), kind.into(), sensor.into(), v));
                }
            }
            ["O", bytes, percent] => self.own = bytes.parse().ok().zip(percent.parse().ok()),
            ["E", why] => self.no_frames = Some(why.into()),
            ["W", why] => self.no_sensors = Some(why.into()),
            ["."] => return true,
            _ => {}
        }
        false
    }

    /// The second that is complete: the frames of `process` and the PC. Forgets everything about it.
    pub fn take(&mut self, process: u32) -> (Vec<f32>, Pc) {
        // A game may have more than one window; the one with the most frames is the game.
        let most = std::mem::take(&mut self.frames).into_iter().filter(|(k, _)| k.0 == process).max_by_key(|(_, v)| v.len());
        let (main, frames) = most.map_or((None, Vec::new()), |(k, v)| (Some(k), v));
        if main != self.main {
            self.fresh.clear();
            self.main = main;
        }
        (frames, self.pc())
    }

    /// The game's frames since the last call, without waiting for the second to be complete.
    pub fn fresh(&mut self) -> Vec<f32> {
        std::mem::take(&mut self.fresh)
    }

    fn pc(&mut self) -> Pc {
        let all = std::mem::take(&mut self.sensors);
        // The graphics card in use is the one with the most in its memory; the other one is part of the processor.
        let vram = |name: &str| all.iter().filter(|s| s.1 == name && s.3 == "D3D Dedicated Memory Used").map(|s| s.4).fold(0.0, f64::max);
        let card = all.iter().filter(|s| s.0.starts_with("Gpu")).map(|s| s.1.as_str()).max_by(|a, b| vram(a).total_cmp(&vram(b))).unwrap_or_default();
        let most = |of: &str, kind: &str, fits: &dyn Fn(&str) -> bool| {
            all.iter().filter(|s| (s.1 == card || s.0 == of) && s.0.starts_with(of) && s.2 == kind && fits(&s.3)).map(|s| s.4).reduce(f64::max)
        };
        let named = |of: &str, kind: &str, name: &str| most(of, kind, &|n| n == name);
        // Without admin rights these are 0.
        let real = |v: Option<f64>| v.filter(|v| *v > 0.5);
        let memory = |sensor: &str| all.iter().find(|s| s.0 == "Memory" && s.1 != "Virtual Memory" && s.2 == "Data" && s.3 == sensor).map(|s| s.4);
        Pc {
            gpu: most("Gpu", "Load", &|n| n.starts_with("D3D 3D")).or(named("Gpu", "Load", "GPU Core")),
            encoder: most("Gpu", "Load", &|n| n.starts_with("D3D Video Encode") || n.starts_with("D3D Video Codec")).or(named("Gpu", "Load", "GPU Video Engine")),
            gpu_temperature: real(named("Gpu", "Temperature", "GPU Core")),
            gpu_watts: real(named("Gpu", "Power", "GPU Package")),
            vram: named("Gpu", "SmallData", "GPU Memory Used").or(named("Gpu", "SmallData", "D3D Dedicated Memory Used")).map(|v| v / 1024.0),
            vram_total: named("Gpu", "SmallData", "GPU Memory Total").map(|v| v / 1024.0),
            cpu: named("Cpu", "Load", "CPU Total"),
            cpu_temperature: real(most("Cpu", "Temperature", &|n| n.starts_with("Core (Tctl") || n == "CPU Package")),
            cpu_watts: real(most("Cpu", "Power", &|n| n == "Package" || n == "CPU Package")),
            ram: memory("Memory Used"),
            ram_total: memory("Memory Used").zip(memory("Memory Available")).map(|(a, b)| a + b),
            own_mb: self.own.map(|o| o.0 / 1048576.0),
            own_cpu: self.own.take().map(|o| o.1),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Game {
    /// Of the last few seconds, and of all of them.
    pub fps: f64,
    pub average: f64,
    /// The frame rate that 1 % and 0.1 % of the frames don't reach. None with too few frames to tell.
    pub low: Option<f64>,
    pub low01: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Summary {
    pub game: Option<Game>,
    pub pc: Pc,
    pub mbps: Option<f64>,
    pub lost_percent: Option<f64>,
}

/// The last so many seconds in the game. What doesn't say anything about the game with the current settings has to be
/// kept away from it: seconds with another window in front, or while things settle.
pub struct Rolling {
    seconds: VecDeque<(Vec<f32>, Pc, Option<Recording>)>,
    pub length: usize,
    /// How many of them count for everything but the lows.
    pub live: usize,
}

impl Rolling {
    pub fn new(live: u32, length: u32) -> Rolling {
        Rolling { seconds: VecDeque::new(), length: length.max(1) as usize, live: live.max(1) as usize }
    }

    pub fn push(&mut self, frames: Vec<f32>, pc: Pc, recording: Option<Recording>) {
        self.seconds.push_back((frames, pc, recording));
        while self.seconds.len() > self.length {
            self.seconds.pop_front();
        }
    }

    pub fn clear(&mut self) {
        self.seconds.clear();
    }

    pub fn len(&self) -> usize {
        self.seconds.len()
    }

    pub fn summary(&self) -> Summary {
        let live = || self.seconds.iter().skip(self.seconds.len().saturating_sub(self.live));
        let mut sums = [(0.0, 0u32); PC_FIELDS];
        for (_, pc, _) in live() {
            let mut pc = *pc;
            for (sum, v) in sums.iter_mut().zip(pc.fields()) {
                if let Some(v) = v {
                    *sum = (sum.0 + *v, sum.1 + 1);
                }
            }
        }
        let mut pc = Pc::default();
        for (field, (sum, n)) in pc.fields().into_iter().zip(sums) {
            *field = (n > 0).then_some(sum / n as f64);
        }
        let recordings: Vec<Recording> = live().filter_map(|s| s.2).collect();
        let (frames, lost) = recordings.iter().fold((0.0, 0.0), |(f, l), r| (f + r.frames, l + r.lost));
        let rates: Vec<f64> = recordings.iter().filter_map(|r| r.mbps).collect();
        Summary {
            game: game(self.seconds.iter().flat_map(|s| s.0.iter().copied()).collect(), live().map(|s| s.0.len()).sum()),
            pc,
            mbps: (!rates.is_empty()).then(|| rates.iter().sum::<f64>() / rates.len() as f64),
            lost_percent: (frames > 0.0).then_some(lost / frames * 100.0),
        }
    }
}

/// `live`: how many of the frames, at the end, are of the last few seconds.
fn game(mut frames: Vec<f32>, live: usize) -> Option<Game> {
    if frames.len() < 10 {
        return None;
    }
    let rate = |f: &[f32]| f.len() as f64 * 1000.0 / f.iter().map(|&f| f as f64).sum::<f64>();
    let average = rate(&frames);
    let fps = if live == 0 { 0.0 } else { rate(&frames[frames.len() - live..]) };
    frames.sort_by(|a, b| b.total_cmp(a));
    // The fastest of the slowest n per thousand.
    let low = |per_mille: usize, least: usize| (frames.len() >= least).then(|| 1000.0 / frames[(frames.len() * per_mille / 1000).max(1) - 1] as f64);
    Some(Game { fps, average, low: low(10, 200), low01: low(1, 1000) })
}

/// Frames that stutters are measured against.
const USUAL: usize = 60;
/// Warnings count the stutters of so many milliseconds.
const RECENT: f64 = 5000.0;

/// Finds micro stutters: single frames that take much longer than those around them. A low frame rate isn't one, nor is
/// a change to another frame rate, nor frames that come in pairs (as with frame generation).
#[derive(Default)]
pub struct Stutters {
    /// Averages of each frame and the one before it.
    pairs: VecDeque<f32>,
    last: Option<f32>,
    clock: f64,
    /// When, and how long the frame took.
    recent: VecDeque<(f64, f32)>,
    /// What a frame usually takes, as of the last stutter.
    pub usual: f32,
    pub total: u32,
}

impl Stutters {
    /// True if this frame is one.
    pub fn push(&mut self, ms: f32) -> bool {
        self.clock += ms as f64;
        while self.recent.front().is_some_and(|r| self.clock - r.0 > RECENT) {
            self.recent.pop_front();
        }
        // Longer than that is loading, or the game was paused.
        if ms >= 1000.0 {
            self.pairs.clear();
            self.last = None;
            return false;
        }
        let Some(last) = self.last.replace(ms) else { return false };
        let pair = (last + ms) / 2.0;
        let mut found = false;
        // (A frame has to be 6 ms late, so most need no closer look.)
        if ms > 6.0 && self.pairs.len() >= USUAL / 2 {
            let middle = |n: usize| {
                let mut v: Vec<f32> = self.pairs.iter().rev().take(n).copied().collect();
                let half = v.len() / 2;
                *v.select_nth_unstable_by(half, f32::total_cmp).1
            };
            // The last few alone notice when the frame rate has changed for good.
            let usual = middle(USUAL).max(middle(5));
            found = ms >= usual * 1.8 && ms - usual >= 6.0 && pair >= usual * 1.3;
            if found {
                self.usual = usual;
                self.total += 1;
                self.recent.push_back((self.clock, ms));
            }
        }
        self.pairs.push_back(pair);
        if self.pairs.len() > USUAL {
            self.pairs.pop_front();
        }
        found
    }

    /// The stutters of the last 5 seconds, and the longest of them.
    pub fn recent(&self) -> (usize, f32) {
        (self.recent.len(), self.recent.iter().map(|r| r.1).fold(0.0, f32::max))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stutters(frames: impl IntoIterator<Item = f32>) -> u32 {
        let mut s = Stutters::default();
        frames.into_iter().for_each(|f| {
            s.push(f);
        });
        s.total
    }

    #[test]
    fn stutters_are_found() {
        let steady = |ms: f32| std::iter::repeat_n(ms, 100);
        assert_eq!(stutters(steady(7.0).chain([25.0]).chain(steady(7.0)).chain([20.0, 1.0])), 2);
        assert_eq!(stutters(steady(16.7).chain([33.4]).chain(steady(16.7))), 1, "a missed refresh at 60 Hz");
        assert_eq!(stutters(steady(4.0).chain((0..100).map(|i| if i % 5 == 0 { 30.0 } else { 4.0 }))), 20, "one after the other");
    }

    #[test]
    fn what_is_no_stutter() {
        let steady = |ms: f32| std::iter::repeat_n(ms, 100);
        assert_eq!(stutters((0..500).map(|i| 7.0 + (i * 37 % 11) as f32 * 0.4)), 0, "ordinary ups and downs");
        assert_eq!(stutters(steady(3.0).chain([8.0]).chain(steady(3.0))), 0, "nobody sees 5 ms");
        assert_eq!(stutters((0..500).map(|i| if i % 2 == 0 { 20.0 } else { 0.5 })), 0, "pairs");
        assert_eq!(stutters(steady(7.0).chain([3000.0]).chain(steady(7.0))), 0, "loading");
        assert!(stutters(steady(7.0).chain(steady(33.0))) <= 3, "another frame rate");
        assert_eq!(stutters([7.0, 50.0, 7.0, 90.0]), 0, "too few frames to know what is usual");
    }

    #[test]
    fn old_stutters_are_forgotten() {
        let mut s = Stutters::default();
        for f in std::iter::repeat_n(10.0, 60).chain([40.0, 10.0, 10.0, 60.0]) {
            s.push(f);
        }
        assert_eq!((s.recent(), s.usual), ((2, 60.0), 10.0));
        (0..501).for_each(|_| {
            s.push(10.0);
        });
        assert_eq!((s.recent(), s.total), ((0, 0.0), 2));
    }

    #[test]
    fn frames_are_handed_out_before_the_second_is_over() {
        let mut r = Reader::default();
        r.line("F\t7\t0x1\t10");
        assert!(r.fresh().is_empty(), "which window is the game isn't known yet");
        r.take(7);
        for l in ["F\t7\t0x1\t11", "F\t7\t0x2\t12", "F\t8\t0x1\t13"] {
            r.line(l);
        }
        assert_eq!((r.fresh(), r.fresh()), (vec![11.0], vec![]));
        r.take(8);
        r.line("F\t7\t0x1\t14");
        assert!(r.fresh().is_empty(), "another game");
    }

    #[test]
    fn frame_rates_and_lows() {
        assert_eq!(game(vec![10.0; 9], 9), None);
        let mut f = vec![10.0f32; 990];
        f.extend([20.0; 9]);
        f.push(50.0);
        let g = game(f, 1000).unwrap();
        assert!((g.fps - 1000.0 / 10.13).abs() < 0.1, "{g:?}");
        assert_eq!((g.low, g.low01), (Some(50.0), Some(20.0)));
        let few = game(vec![10.0; 300], 300).unwrap();
        assert!(few.low.is_some() && few.low01.is_none(), "0.1 % of 300 frames is nothing");
    }

    #[test]
    fn a_second_from_the_helper() {
        let mut r = Reader::default();
        for l in [
            "F\t7\t0x1\t10.5", "F\t7\t0x1\t9.5", "F\t7\t0x2\t100", "F\t8\t0x1\t1", "F\t7\t0x1\tNA",
            "V\tGpuNvidia\tCard\tSmallData\tD3D Dedicated Memory Used\t5000", "V\tGpuAmd\tInside\tSmallData\tD3D Dedicated Memory Used\t100",
            "V\tGpuNvidia\tCard\tLoad\tD3D 3D\t97", "V\tGpuAmd\tInside\tLoad\tD3D 3D\t99", "V\tGpuNvidia\tCard\tLoad\tD3D Video Encode\t23",
            "V\tGpuNvidia\tCard\tLoad\tD3D Video Encode\t3", "V\tCpu\tRyzen\tLoad\tCPU Total\t31.5", "V\tCpu\tRyzen\tTemperature\tCore (Tctl/Tdie)\t0",
            "V\tMemory\tVirtual Memory\tData\tMemory Used\t20", "V\tMemory\tTotal Memory\tData\tMemory Used\t12", "V\tMemory\tTotal Memory\tData\tMemory Available\t20",
            "O\t104857600\t0.5", "nonsense", "",
        ] {
            assert!(!r.line(l));
        }
        assert!(r.line("."));
        let (frames, pc) = r.take(7);
        assert_eq!(frames, [10.5, 9.5]);
        assert_eq!((pc.gpu, pc.encoder, pc.cpu, pc.cpu_temperature), (Some(97.0), Some(23.0), Some(31.5), None));
        assert_eq!((pc.ram, pc.ram_total, pc.own_mb, pc.own_cpu), (Some(12.0), Some(32.0), Some(100.0), Some(0.5)));
        assert_eq!(r.take(7), (vec![], Pc::default()), "nothing is counted twice");
    }

    #[test]
    fn only_the_last_seconds_count() {
        let mut r = Rolling::new(3, 3);
        for load in [100.0, 10.0, 20.0, 30.0] {
            r.push(vec![10.0; 100], Pc { gpu: Some(load), ..Default::default() }, Some(Recording { frames: 60.0, lost: 3.0, mbps: None }));
        }
        let s = r.summary();
        assert_eq!((r.len(), s.pc.gpu, s.pc.cpu, s.lost_percent, s.mbps), (3, Some(20.0), None, Some(5.0), None));
        r.clear();
        assert_eq!(r.summary(), Summary::default());
    }

    #[test]
    fn the_rate_follows_quickly_and_the_lows_remember() {
        let mut r = Rolling::new(2, 10);
        for ms in [10.0, 10.0, 10.0, 5.0, 5.0] {
            r.push(vec![ms; (1000.0 / ms) as usize], Pc { gpu: Some(ms as f64), ..Default::default() }, None);
        }
        let s = r.summary();
        let g = s.game.unwrap();
        assert_eq!((g.fps, g.average, g.low, s.pc.gpu), (200.0, 140.0, Some(100.0), Some(5.0)));
    }
}
