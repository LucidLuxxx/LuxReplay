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
        let frames = std::mem::take(&mut self.frames).into_iter().filter(|(k, _)| k.0 == process).map(|(_, v)| v).max_by_key(Vec::len);
        (frames.unwrap_or_default(), self.pc())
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

#[cfg(test)]
mod tests {
    use super::*;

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
