//! Grades for a recording: how good is the clip, and how little does the game notice? "Optimize" ranks its
//! settings by them and "Test My Game" uses the same scales, so the two can be compared.
//!
//! Both run from 0 to 100, and more is better.

use crate::optimize::plan::{Measured, PictureScore, Priority};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
pub struct Grades {
    /// None = the picture could not be compared with the original.
    pub quality: Option<f64>,
    pub performance: f64,
    /// Both together, weighted by what the user finds most important, less something for large files. Only of Optimize.
    #[serde(default)]
    pub overall: Option<f64>,
}

/// A curve through these points, straight in between and level outside.
fn curve(points: &[(f64, f64)], x: f64) -> f64 {
    let last = points[points.len() - 1];
    if x <= points[0].0 {
        return points[0].1;
    }
    points.windows(2).find(|p| x <= p[1].0).map_or(last.1, |p| p[0].1 + (p[1].1 - p[0].1) * (x - p[0].0) / (p[1].0 - p[0].0))
}

/// How a picture looks, by its SSIM. The worst moments count as much as the average: that is where people notice blocks.
/// The points were set by eye, with stills of the test scene; see `Priority::invisible` for what is seen at which figure.
pub fn picture(p: &PictureScore) -> f64 {
    const POINTS: [(f64, f64); 9] = [(0.75, 0.0), (0.86, 40.0), (0.89, 60.0), (0.905, 70.0), (0.917, 80.0), (0.935, 90.0), (0.956, 96.0), (0.99, 99.0), (0.99999, 100.0)];
    curve(&POINTS, (p.ssim + p.worst) / 2.0)
}

/// The clip as a whole. `lost` and `repeated` are shares of its frames, 0 to 1; one that is missing shows as a jump,
/// and one that is repeated as a slight stutter, of which a single percent is never seen.
pub fn quality(p: &PictureScore, lost: f64, repeated: f64) -> f64 {
    (picture(p) - lost * 300.0 - (repeated - 0.01).max(0.0) * 100.0).max(0.0)
}

/// What the game notices of a recording. All of it is what the recording adds.
#[derive(Clone, Copy, Debug, Default)]
pub struct Impact {
    /// Percent of the game's average fps, and of its slowest moments.
    pub fps: f64,
    pub low: f64,
    /// Over six seconds.
    pub stutters: f64,
    /// Percent of the graphics card's video encoder.
    pub encoder: Option<f64>,
    /// Frames wait for the game to make room, which gets worse the more demanding it is.
    pub waiting: bool,
}

/// 3% less is too little to feel (A), 5% most people don't notice (B), and beyond 8% it shows (C and less).
pub fn performance(i: &Impact) -> f64 {
    const POINTS: [(f64, f64); 7] = [(0.0, 100.0), (3.0, 90.0), (5.0, 80.0), (8.0, 70.0), (12.0, 60.0), (20.0, 40.0), (40.0, 0.0)];
    let fps = curve(&POINTS, i.fps.max(0.0));
    // The slowest moments always vary a little more than the average.
    let uneven = (i.low - i.fps.max(0.0) - 3.0).max(0.0);
    // Games don't use the video encoder, so its work only costs heat, and the room for heavier scenes.
    let work = i.encoder.map_or(0.0, |e| (e - 20.0).max(0.0) * 0.05 + e * 0.005);
    let all = (fps - uneven - (i.stutters - 1.0).max(0.0) * 3.0 - work).max(0.0);
    if i.waiting { all.min(59.0) } else { all }
}

impl Impact {
    /// What these settings add to a recorder that does as little as possible. `floor`: what that one costs, in percent of
    /// (average, slowest moments); `losses`: the same of this recording; `usual`: the stutters the game has by itself.
    pub fn beyond(floor: (f64, f64), losses: (f64, f64), usual: f64, m: &Measured, waiting: bool) -> Impact {
        let more = |lost: f64, floor: f64, chance: f64| (lost - floor - chance).max(0.0);
        Impact {
            fps: more(losses.0, floor.0, m.fps_error),
            low: more(losses.1, floor.1, m.low_error),
            stutters: (m.stutters as f64 - usual).max(0.0) * 6.0 / m.seconds.max(6.0),
            encoder: m.encoder,
            waiting,
        }
    }
}

/// Points of quality, points of performance, and points per doubling of the bitrate.
#[derive(Clone, Copy, Debug)]
struct Weights {
    quality: f64,
    performance: f64,
    size: f64,
}

impl Priority {
    fn weights(self) -> Weights {
        match self {
            Priority::Games => Weights { quality: 0.4, performance: 0.6, size: 4.2 },
            Priority::Balanced => Weights { quality: 0.5, performance: 0.5, size: 3.6 },
            Priority::Clips => Weights { quality: 0.7, performance: 0.3, size: 1.5 },
        }
    }
}

/// Without upper and lower end, so that any two can be compared. `mbps` counts as if the picture were 1080p at 60 fps;
/// 25 of them are what such a clip takes at least to look good. What is missing to a B in quality counts twice: fewer
/// bits hardly give a game any fps back, so small files alone are no reason for clips that look soft.
pub fn overall(priority: Priority, quality: f64, performance: f64, mbps: f64) -> f64 {
    let w = priority.weights();
    let quality = quality - (80.0 - quality).max(0.0);
    quality * w.quality + performance * w.performance - w.size * (mbps.max(0.1) / 25.0).log2()
}

/// The bitrate as if the picture were 1080p at 60 fps.
pub fn even_mbps(mbps: f64, (w, h): (u32, u32), fps: u32) -> f64 {
    mbps * (1920.0 * 1080.0 * 60.0) / (w as f64 * h as f64 * fps as f64).max(1.0)
}

pub fn letter(score: f64) -> &'static str {
    match score.round() {
        s if s >= 97.0 => "A+",
        s if s >= 90.0 => "A",
        s if s >= 80.0 => "B",
        s if s >= 70.0 => "C",
        s if s >= 60.0 => "D",
        _ => "F",
    }
}

/// "A (93)"
pub fn text(score: f64) -> String {
    let score = score.clamp(0.0, 100.0);
    format!("{} ({score:.0})", letter(score))
}

pub fn quality_words(score: f64) -> &'static str {
    match letter(score) {
        "A+" => "as good as the original",
        "A" => "hard to tell from the original while things move",
        "B" => "good, with some fine detail lost in fast action",
        "C" => "a little soft in fast action",
        "D" => "visibly worse than the original in fast action",
        _ => "blurry, blocky or not smooth",
    }
}

pub fn performance_words(score: f64) -> &'static str {
    match letter(score) {
        "A+" => "the game doesn't notice it",
        "A" => "too little to feel",
        "B" => "most people won't feel it",
        "C" => "you may feel it",
        "D" => "you will probably feel it",
        _ => "the game suffers from it",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(ssim: f64, worst: f64) -> PictureScore {
        PictureScore { ssim, worst }
    }

    #[test]
    fn better_pictures_and_smoother_clips_get_better_grades() {
        // Measured with NVENC H.264 at 1080p and 60 fps: about 18, 42, 103, 240 Mbps, and lossless
        let all = [p(0.905, 0.89), p(0.926, 0.909), p(0.951, 0.9235), p(0.983, 0.973), p(1.0, 1.0)].map(|p| picture(&p));
        assert!(all.windows(2).all(|w| w[0] < w[1]), "{all:?}");
        assert_eq!(all.map(letter), ["D", "B", "A", "A+", "A+"], "{all:?}");
        let good = p(0.951, 0.9235);
        assert_eq!(quality(&good, 0.0, 0.01), picture(&good));
        assert!(quality(&good, 0.0, 0.2) < 75.0 && quality(&good, 0.7, 0.0) == 0.0);
        assert_eq!(picture(&p(0.0, 0.0)), 0.0);
    }

    #[test]
    fn the_less_a_game_notices_the_better_the_grade() {
        let of = |fps: f64| letter(performance(&Impact { fps, low: fps, ..Impact::default() }));
        assert_eq!([0.0, 2.0, 4.0, 7.0, 11.0, 25.0, 90.0].map(of), ["A+", "A", "B", "C", "D", "F", "F"]);
        let same = Impact { fps: 1.0, low: 1.0, ..Impact::default() };
        let base = performance(&same);
        assert!(performance(&Impact { low: 20.0, ..same }) < base - 10.0);
        assert!(performance(&Impact { stutters: 5.0, ..same }) < base - 10.0);
        // A busy encoder is no harm to the game, but between two that cost the same, the lighter one is better.
        let busy = performance(&Impact { encoder: Some(70.0), ..same });
        assert!(busy < base && busy > base - 5.0);
        assert_eq!(letter(performance(&Impact { waiting: true, ..same })), "F");
    }

    #[test]
    fn only_what_the_settings_add_counts() {
        let m = Measured { fps_error: 0.1, seconds: 6.0, ..Measured::default() };
        let none = Impact::beyond((7.0, 7.0), (5.0, 6.0), 0.0, &m, false);
        assert_eq!((none.fps, none.low), (0.0, 0.0), "less than the bare recorder is chance");
        assert!((Impact::beyond((7.0, 7.0), (9.0, 7.0), 0.0, &m, false).fps - 1.9).abs() < 1e-9);
    }

    #[test]
    fn what_matters_most_decides_what_is_best() {
        // (quality, Mbps) of real settings on the PC LuxReplay is made on; none of them costs the game more than the others
        let all = [(66.0, 18.0), (75.0, 30.0), (80.5, 44.0), (91.0, 103.0), (98.0, 239.0)];
        let best = |priority| all.iter().max_by(|a, b| overall(priority, a.0, 99.0, a.1).total_cmp(&overall(priority, b.0, 99.0, b.1))).unwrap().1;
        assert_eq!([Priority::Games, Priority::Balanced, Priority::Clips].map(best), [44.0, 103.0, 239.0]);
        // Fps outweigh a slightly better picture.
        assert!(overall(Priority::Balanced, 91.0, 99.0, 100.0) > overall(Priority::Balanced, 94.0, 88.0, 100.0));
        assert_eq!(even_mbps(100.0, (3840, 2160), 60), 25.0);
    }

    #[test]
    fn a_grade_reads_well() {
        assert_eq!((text(96.6), text(89.4), text(120.0), text(-3.0)), ("A+ (97)".into(), "B (89)".into(), "A+ (100)".into(), "F (0)".into()));
    }
}
