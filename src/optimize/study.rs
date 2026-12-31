//! What the lab finds out: how good the picture is, how large, and how much work, for the settings the test starts from
//! and for each of them changed by itself. Pure logic, like plan.rs.
//!
//! What is still worth trying is put together from these parts. That can be wrong, because the options influence each
//! other: H.264 with P7 takes an RTX 3080 Ti twice as long with a single pass as with two. So whatever such a sum
//! would decide is measured as a whole first (`exact`).

use super::knowledge::{on_scale, quality_modes, LEVELS};
use super::looks::Look;
use super::plan::Priority;
use crate::encopts::*;
use crate::system::EncoderCaps;

/// Position in one of the lists of choices, which all go from the lightest to the heaviest.
pub fn rank(list: &[Choice], value: &str) -> usize {
    list.iter().position(|c| c.0 == value).unwrap_or(0)
}

/// Does `a` ask for at least as much as `b` in every option?
pub fn at_least(a: &EncoderSettings, b: &EncoderSettings) -> bool {
    rank(a.encoder.presets(), &a.preset) >= rank(b.encoder.presets(), &b.preset)
        && rank(MULTIPASS, &a.multipass) >= rank(MULTIPASS, &b.multipass)
        && a.adaptive_quantization >= b.adaptive_quantization
        && a.lookahead >= b.lookahead
        && (a.tuning == "uhq") >= (b.tuning == "uhq")
}

/// The same encoder options, whatever the rate control?
pub fn same_effort(a: &EncoderSettings, b: &EncoderSettings) -> bool {
    a.encoder == b.encoder && at_least(a, b) && at_least(b, a)
}

/// LuxReplay's recommended default settings, as far as this PC has them. What isn't tested stays as
/// the user has it.
pub fn recommended(caps: &EncoderCaps, start: &EncoderSettings) -> EncoderSettings {
    let mut s = EncoderSettings::defaults(caps.kind);
    s.keyint_sec = start.keyint_sec;
    if start.encoder == caps.kind {
        s.b_frames = start.b_frames;
        s.profile.clone_from(&start.profile);
        s.custom.clone_from(&start.custom); // made for this encoder, so they stay
    }
    caps.fit(&mut s);
    s.sanitize();
    s
}

/// The start and each option changed by itself. (Not Ultra High Quality: it is made for offline work.)
pub fn efforts(caps: &EncoderCaps, start: &EncoderSettings) -> Vec<EncoderSettings> {
    let f = fields(start.encoder, start.rate_control);
    let mut all = vec![start.clone()];
    // The slower ones of x264 take far too much of the processor next to a game.
    let presets = if caps.kind == VideoEncoderKind::X264 { &caps.kind.presets()[..6] } else { caps.kind.presets() };
    all.extend(presets.iter().map(|p| EncoderSettings { preset: p.0.into(), ..start.clone() }));
    if f.lookahead {
        all.push(EncoderSettings { lookahead: !start.lookahead, ..start.clone() });
    }
    if f.adaptive_quantization {
        all.push(EncoderSettings { adaptive_quantization: !start.adaptive_quantization, ..start.clone() });
    }
    if f.multipass {
        // Constant QP has no bitrate to plan, so a full second pass can't bring anything.
        let passes = if start.rate_control == RateControl::Cqp { &MULTIPASS[..2] } else { MULTIPASS };
        all.extend(passes.iter().map(|m| EncoderSettings { multipass: m.0.into(), ..start.clone() }));
    }
    unique(caps, all)
}

/// The start with every quality level from 16 to 24, in each way to aim for a quality. `most`: what file size and
/// memory allow, in kbps.
pub fn levels(caps: &EncoderCaps, start: &EncoderSettings, most: u32) -> Vec<EncoderSettings> {
    let mut all = vec![start.clone()];
    if start.rate_control == RateControl::Vbr {
        for part in [0.5, 0.7, 1.4, 2.0] {
            let kbps = ((start.bitrate_kbps as f64 * part) as u32).min(most * 4 / 5).max(MIN_BITRATE);
            all.push(EncoderSettings { bitrate_kbps: kbps, max_bitrate_kbps: (kbps * 3 / 2).min(most), ..start.clone() });
        }
    } else {
        for rate_control in quality_modes(caps, fields(start.encoder, start.rate_control).max_bitrate) {
            for q in LEVELS.map(|q| on_scale(start.encoder, q)) {
                let s = EncoderSettings { rate_control, ..start.clone() };
                all.push(if rate_control == RateControl::Cqp { EncoderSettings { cqp: q, ..s } } else { EncoderSettings { target_quality: q, ..s } });
            }
        }
    }
    unique(caps, all)
}

fn unique(caps: &EncoderCaps, all: Vec<EncoderSettings>) -> Vec<EncoderSettings> {
    let mut list: Vec<EncoderSettings> = Vec::new();
    for mut s in all {
        caps.fit(&mut s);
        s.sanitize();
        if !list.contains(&s) {
            list.push(s);
        }
    }
    list
}

/// "P5, two passes, look-ahead"
pub fn effort_name(s: &EncoderSettings) -> String {
    let preset = s.encoder.presets().iter().find(|p| p.0 == s.preset).map_or(s.preset.as_str(), |p| p.1);
    let mut name = preset.split(':').next().unwrap_or(preset).to_string();
    let f = fields(s.encoder, s.rate_control);
    let passes = match s.multipass.as_str() {
        "qres" => "two passes",
        "fullres" => "two full passes",
        _ => "single pass",
    };
    for (on, what) in [
        (f.multipass, passes),
        (f.tuning && s.tuning == "uhq", "Ultra High Quality"),
        (f.lookahead && s.lookahead && s.tuning != "uhq", "look-ahead"),
        (f.adaptive_quantization && s.adaptive_quantization, "adaptive quantization"),
    ] {
        if on {
            name += ", ";
            name += what;
        }
    }
    name
}

/// "Constant QP 20", "Variable Bitrate 40 Mbps"
pub fn rate_name(s: &EncoderSettings) -> String {
    let f = fields(s.encoder, s.rate_control);
    let mut name = match s.rate_control {
        RateControl::Cqvbr => format!("Target Quality {}", s.target_quality),
        RateControl::Crf => format!("Constant Rate Factor {}", s.target_quality),
        RateControl::Cqp => format!("Constant QP {}", s.cqp),
        rc => rc.label().to_string(),
    };
    if f.bitrate {
        name += &format!(" {} Mbps", s.bitrate_kbps / 1000);
    }
    if f.max_bitrate {
        name += &format!(", at most {} Mbps", s.max_bitrate_kbps / 1000);
    }
    name
}

/// Complete settings with what is known about them.
#[derive(Clone, Debug)]
pub struct Candidate {
    pub s: EncoderSettings,
    pub look: Look,
    /// Measured exactly like this, not put together from its parts.
    pub exact: bool,
}

/// All that was measured.
pub struct Lab {
    pub start: (EncoderSettings, Look),
    /// The start with one option changed.
    pub efforts: Vec<(EncoderSettings, Look)>,
    /// The start with another quality level or rate control. The start itself comes first.
    pub levels: Vec<(EncoderSettings, Look)>,
}

impl Lab {
    /// Both lists begin with the start. `look` returns None where something doesn't work here. None if not even the start
    /// can be measured.
    pub fn explore(efforts: Vec<EncoderSettings>, levels: Vec<EncoderSettings>, look: &mut dyn FnMut(&[EncoderSettings]) -> Vec<Option<Look>>) -> Option<Lab> {
        let split = efforts.len();
        let list: Vec<_> = efforts.into_iter().chain(levels.into_iter().skip(1)).collect();
        let good = |l: &Look| l.kbps > 0.0 && l.ms > 0.0 && l.db.is_finite();
        let mut looks: Vec<Option<Look>> = look(&list).into_iter().map(|l| l.filter(good)).collect();
        looks.resize(list.len(), None);
        let found = |range: std::ops::Range<usize>| range.filter_map(|i| Some((list[i].clone(), looks[i]?))).collect::<Vec<_>>();
        let start = (list[0].clone(), looks[0]?);
        let mut all = vec![start.clone()];
        all.extend(found(split..list.len()));
        Some(Lab { start, efforts: found(1..split), levels: all })
    }

    /// Decibels that twice the data brings.
    pub fn slope(&self) -> f64 {
        let of = || self.levels.iter().filter(|l| l.0.rate_control == self.start.0.rate_control).map(|l| &l.1);
        match (of().min_by(|a, b| a.kbps.total_cmp(&b.kbps)), of().max_by(|a, b| a.kbps.total_cmp(&b.kbps))) {
            (Some(a), Some(b)) if b.kbps > a.kbps * 1.2 => ((b.db - a.db) / (b.kbps / a.kbps).log2()).clamp(0.3, 6.0),
            _ => 1.5,
        }
    }

    /// Percent of data that `b` saves for the same picture, compared with `a`.
    pub fn saves(&self, a: &Look, b: &Look) -> f64 {
        let better = (b.db - a.db) - (b.kbps / a.kbps).log2() * self.slope();
        (1.0 - (-better / self.slope()).exp2()) * 100.0
    }

    /// Every combination of what was measured, with each option's part added up.
    pub fn candidates(&self) -> Vec<Candidate> {
        let (start, base) = &self.start;
        // What each choice of an option adds: (settings with it, decibels, times the size, times the work).
        type Part = (EncoderSettings, f64, f64, f64);
        let choices = |changed: &dyn Fn(&EncoderSettings) -> bool| -> Vec<Part> {
            let with = self.efforts.iter().filter(|e| changed(&e.0)).map(|(s, l)| (s.clone(), l.db - base.db, l.kbps / base.kbps, l.ms / base.ms));
            std::iter::once((start.clone(), 0.0, 1.0, 1.0)).chain(with).collect()
        };
        let presets = choices(&|s| s.preset != start.preset);
        let ahead = choices(&|s| s.lookahead != start.lookahead);
        let adaptive = choices(&|s| s.adaptive_quantization != start.adaptive_quantization);
        let passes = choices(&|s| s.multipass != start.multipass);
        let mut combined: Vec<[&Part; 4]> = Vec::new();
        for p in &presets {
            for l in &ahead {
                for a in &adaptive {
                    combined.extend(passes.iter().map(|m| [p, l, a, m]));
                }
            }
        }
        let mut all = Vec::new();
        for (level, look) in &self.levels {
            for parts in &combined {
                let [p, l, a, m] = parts;
                let s = EncoderSettings { preset: p.0.preset.clone(), lookahead: l.0.lookahead, adaptive_quantization: a.0.adaptive_quantization, multipass: m.0.multipass.clone(), ..level.clone() };
                let more: f64 = parts.iter().map(|x| x.1).sum();
                let size: f64 = parts.iter().map(|x| x.2).product();
                // At its ceiling an encoder can't take any more.
                let size = if look.capped > 0.5 { size.min(1.0) } else { size };
                let work: f64 = parts.iter().map(|x| x.3).product();
                // The part of the error that is left shrinks or grows by the same factor.
                let left = 10f64.powf(-more / 10.0);
                let changed = parts.iter().filter(|x| x.0 != *start).count();
                all.push(Candidate {
                    exact: changed == 0 || (changed == 1 && level == start),
                    look: Look { kbps: look.kbps * size, db: look.db + more, ms: look.ms * work, ssim: 1.0 - (1.0 - look.ssim) * left, worst: 1.0 - (1.0 - look.worst) * left, ..*look },
                    s,
                });
            }
        }
        all
    }
}

impl Priority {
    /// SSIM from which on nobody sees a difference in a moving picture any more. Set by eye, with stills of the test scene as
    /// NVENC H.264 leaves them at 60 fps. Its walls have a fine grain, so the figures are lower than those of most films.
    /// At 0.90 (18 Mbps) the grain is gone, at 0.92 (45) some of it is, at 0.935 (92) hardly any, and at 0.956 (157) even
    /// the stills look like the original.
    fn enough(self) -> f64 {
        match self {
            Priority::Games => 0.920,
            Priority::Balanced => 0.938,
            Priority::Clips => 0.956,
        }
    }

    /// (The worst moments count as much as the average: that is where people notice blocks.)
    pub fn invisible(self, l: &Look) -> bool {
        (l.ssim + l.worst) / 2.0 >= self.enough()
    }
}
