//! What is known about the encoder settings before anything is measured: what each of them does, what it takes, and which
//! of them to suspect when a recording goes wrong. The search asks here what to change next, and then measures
//! whether that was right. Pure data and logic.
//!
//! Sources: OBS's guides (obsproject.com/kb/advanced-recording-settings-guide and /advanced-nvenc-options), NVIDIA's NVENC
//! programming guide, and LuxReplay's own measurements where a comment says so.

use super::plan::Symptom;
use super::study::rank;
use crate::encopts::*;
use crate::system::EncoderCaps;

// ---- quality levels -----------------------------------------------------------------------------

/// The quality levels worth testing, on the scale up to 51. Below 16 files grow and nobody sees why; above 24 fast scenes
/// get visibly worse. Two steps are a quarter more or less data.
pub const LEVELS: [u32; 5] = [16, 18, 20, 22, 24];

/// The same quality on the encoder's own scale: AV1's runs to 63.
pub fn on_scale(encoder: VideoEncoderKind, level: u32) -> u32 {
    level * encoder.max_qp() / 51
}

/// Finest and coarsest level that is ever tried, on the encoder's own scale.
pub fn quality_range(encoder: VideoEncoderKind) -> (u32, u32) {
    (on_scale(encoder, LEVELS[0]), on_scale(encoder, LEVELS[LEVELS.len() - 1]))
}

// ---- rate controls ------------------------------------------------------------------------------

/// The ways that aim for a quality, which is what a recording wants. A bitrate is only a means to keep files small. x264's
/// constant QP is left out: CRF is the same with better sense for motion.
pub fn quality_modes(caps: &EncoderCaps, needs_ceiling: bool) -> Vec<RateControl> {
    let wanted: &[RateControl] = if caps.kind.is_hardware() { &[RateControl::Cqp, RateControl::Cqvbr] } else { &[RateControl::Crf] };
    wanted.iter().copied().filter(|&rc| caps.rate_controls.contains(&rc) && (!needs_ceiling || fields(caps.kind, rc).max_bitrate)).collect()
}

/// The best way to record when a file size or the memory sets a limit.
pub fn mode_with_ceiling(caps: &EncoderCaps) -> Option<RateControl> {
    quality_modes(caps, true).first().copied().or_else(|| caps.rate_controls.contains(&RateControl::Vbr).then_some(RateControl::Vbr))
}

pub fn about_mode(rc: RateControl) -> &'static str {
    match rc {
        RateControl::Cqp => "Constant QP gives every frame the same quality and lets the size follow. The encoder has nothing to plan, so it is the simplest and the most even, but nothing limits the size of busy scenes.",
        RateControl::Cqvbr => "A target quality also lets the size follow the scene, but never above the maximum bitrate. That makes it the right choice when files or memory have a limit.",
        RateControl::Crf => "A constant rate factor keeps the picture equally good to the eye and saves where motion hides it.",
        RateControl::Vbr => "A variable bitrate keeps files predictable. Busy scenes get more, but not always enough.",
        RateControl::Cbr => "A constant bitrate is made for streaming. In a recording it wastes space on quiet scenes and starves busy ones.",
        RateControl::Lossless => "Lossless keeps every pixel, in files ten times as large.",
    }
}

// ---- the settings -------------------------------------------------------------------------------

/// The settings that can be to blame. (Not B-frames, keyframe interval and profile: they don't change how a game runs.)
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Knob {
    LookAhead,
    Adaptive,
    Tuning,
    Passes,
    Preset,
    /// The quality level or bitrate: how much data there is.
    Bits,
}

impl Knob {
    pub const ALL: [Knob; 6] = [Knob::LookAhead, Knob::Adaptive, Knob::Tuning, Knob::Passes, Knob::Preset, Knob::Bits];

    pub fn name(self) -> &'static str {
        match self {
            Knob::LookAhead => "Look-ahead",
            Knob::Adaptive => "Adaptive quantization",
            Knob::Tuning => "Ultra High Quality tuning",
            Knob::Passes => "The second pass",
            Knob::Preset => "The preset",
            Knob::Bits => "The quality level",
        }
    }

    /// What it does and what it takes.
    pub fn about(self, s: &EncoderSettings, fps: u32) -> String {
        match self {
            Knob::LookAhead => {
                let ms = LOOKAHEAD_FRAMES as f64 * 1000.0 / fps.max(1) as f64;
                format!("It holds {LOOKAHEAD_FRAMES} frames back ({ms:.0} ms at {fps} fps) to see what is coming. That delay matters for streams, not for clips, but the frames take up video memory, and looking at them is work for the part of the card that games use.")
            }
            Knob::Adaptive => "It moves data to where eyes notice flaws. A part of that can run on the side of the graphics card that games use, so it is the first suspect when frames have to wait.".into(),
            Knob::Tuning => "It is made for offline work. For games it is a bad choice, because the encoder gets much slower.".into(),
            Knob::Passes if s.rate_control == RateControl::Cqp => "A second pass helps the encoder to spread a bitrate. Constant QP has none to spread, so here it has little to do.".into(),
            Knob::Passes => "It lets the encoder plan where a frame needs its data. Quarter resolution does most of that for little work; full resolution is a lot of work for little more.".into(),
            Knob::Preset => if s.encoder.is_hardware() { "It decides how hard the video encoder tries. Games don't use that part of the card, so it is nearly free until the encoder is full; then frames are lost." } else { "It decides how hard the processor works, which games need too." }.into(),
            Knob::Bits => "Lower numbers mean more data. That hardly costs a game any speed: it costs disk space and memory. As a rule of thumb, six steps double the size, and fast action grows more.".into(),
        }
    }

    /// The same settings with one step less of this. None = there is nothing to take away.
    pub fn relax(self, s: &EncoderSettings) -> Option<EncoderSettings> {
        let f = fields(s.encoder, s.rate_control);
        let same = || s.clone();
        match self {
            Knob::LookAhead => (f.lookahead && s.lookahead).then(|| EncoderSettings { lookahead: false, ..same() }),
            Knob::Adaptive => (f.adaptive_quantization && s.adaptive_quantization).then(|| EncoderSettings { adaptive_quantization: false, ..same() }),
            Knob::Tuning => (f.tuning && s.tuning == "uhq").then(|| EncoderSettings { tuning: "hq".into(), ..same() }),
            Knob::Passes => {
                let at = rank(MULTIPASS, &s.multipass);
                let to = if s.rate_control == RateControl::Cqp { 0 } else { at.saturating_sub(1) };
                (f.multipass && at > 0).then(|| EncoderSettings { multipass: MULTIPASS[to].0.into(), ..same() })
            }
            Knob::Preset => {
                let presets = s.encoder.presets();
                let at = rank(presets, &s.preset);
                (at > 0).then(|| EncoderSettings { preset: presets[at - 1].0.into(), ..same() })
            }
            Knob::Bits => {
                let (fine, coarse) = quality_range(s.encoder);
                let step = on_scale(s.encoder, 2);
                let coarser = |q: u32| (q < coarse).then(|| (q + step).clamp(fine, coarse));
                if f.cqp {
                    Some(EncoderSettings { cqp: coarser(s.cqp)?, ..same() })
                } else if f.target_quality {
                    Some(EncoderSettings { target_quality: coarser(s.target_quality)?, ..same() })
                } else {
                    // A quarter less, like two steps of quality.
                    let less = |kbps: u32| (kbps * 3 / 4).max(MIN_BITRATE);
                    (f.bitrate && s.bitrate_kbps > 4000).then(|| EncoderSettings { bitrate_kbps: less(s.bitrate_kbps), max_bitrate_kbps: less(s.max_bitrate_kbps), ..same() })
                }
            }
        }
    }

    /// Which of them differ between two settings?
    pub fn between(a: &EncoderSettings, b: &EncoderSettings) -> Vec<Knob> {
        let differs = |k: &Knob| match k {
            Knob::LookAhead => a.lookahead != b.lookahead,
            Knob::Adaptive => a.adaptive_quantization != b.adaptive_quantization,
            Knob::Tuning => a.tuning != b.tuning,
            Knob::Passes => a.multipass != b.multipass,
            Knob::Preset => a.preset != b.preset,
            Knob::Bits => (a.cqp, a.target_quality, a.bitrate_kbps, a.max_bitrate_kbps, a.rate_control) != (b.cqp, b.target_quality, b.bitrate_kbps, b.max_bitrate_kbps, b.rate_control),
        };
        Knob::ALL.into_iter().filter(differs).collect()
    }

    /// Is it switched on? Only for those that can be.
    pub fn is_on(self, s: &EncoderSettings) -> bool {
        matches!(self, Knob::LookAhead | Knob::Adaptive | Knob::Tuning) && self.relax(s).is_some()
    }
}

// ---- the diagnosis ------------------------------------------------------------------------------

/// What usually causes it, the most likely first, with the reason to think so. Only what these settings really use.
pub fn suspects(symptom: Symptom, s: &EncoderSettings) -> Vec<(Knob, &'static str)> {
    use Knob::*;
    let list: &[(Knob, &str)] = match symptom {
        Symptom::None => &[],
        Symptom::Failed => &[
            (LookAhead, "not every graphics card has it"),
            (Adaptive, "not every graphics card has it"),
            (Tuning, "only newer graphics cards have it"),
            (Passes, "older graphics cards don't have it"),
        ],
        // Measured on an RTX 3080 Ti: 3 ms per frame next to a game at 300 fps, 46 next to one at 100.
        Symptom::Waiting => &[
            (Adaptive, "the driver does a part of it on the side of the graphics card that draws the game, so each frame waits for its turn"),
            (LookAhead, "it looks at the frames with the side of the graphics card that draws the game"),
            (Preset, "a faster one leaves more time to wait"),
        ],
        Symptom::EncoderFull => &[
            (Tuning, "it makes the encoder much slower"),
            (Passes, "every frame is worked on twice"),
            (LookAhead, "it looks at every frame once more"),
            (Preset, "slower presets take more of the encoder's time for each frame"),
            (Adaptive, "it analyzes every frame first"),
            (Bits, "more data takes a little longer to write"),
        ],
        Symptom::ProcessorFull => &[(Preset, "with this encoder it decides how much of the processor is used"), (Bits, "more data is more work for the processor")],
        Symptom::GameSlower => &[
            (LookAhead, "it uses the side of the graphics card that draws the game"),
            (Adaptive, "a part of it uses the side of the graphics card that draws the game"),
            (Tuning, "it uses a look-ahead of its own"),
            (Passes, "the first pass works with a scaled copy of every frame"),
            (Bits, "more data has to go through the graphics card's memory, which the game needs too"),
            (Preset, "slower presets read the graphics card's memory more often"),
        ],
        Symptom::Stutter => &[
            (LookAhead, "its work comes in bursts, on the side of the graphics card that draws the game"),
            (Adaptive, "its work competes with the game's for the same part of the graphics card"),
            (Tuning, "it uses a look-ahead of its own"),
            (Preset, "slower presets keep the graphics card's memory busy"),
            (Passes, "the first pass works with a scaled copy of every frame"),
            (Bits, "large frames have to be fetched from the graphics card"),
        ],
        Symptom::Gaps => &[
            (LookAhead, "it holds on to frames, and the encoder isn't busy, so it isn't too much work but too much waiting"),
            (Adaptive, "frames can wait for it although the encoder has room"),
            (Tuning, "it holds on to frames for a look-ahead of its own"),
            (Preset, "the slowest ones look ahead by themselves"),
        ],
    };
    list.iter().copied().filter(|(k, _)| k.relax(s).is_some()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use VideoEncoderKind as Enc;

    fn heavy() -> EncoderSettings {
        EncoderSettings { preset: "p7".into(), multipass: "fullres".into(), lookahead: true, adaptive_quantization: true, ..EncoderSettings::defaults(Enc::NvencH264) }
    }

    #[test]
    fn the_first_suspect_fits_the_symptom() {
        let first = |symptom| suspects(symptom, &heavy())[0].0;
        assert_eq!(first(Symptom::Stutter), Knob::LookAhead);
        assert_eq!(first(Symptom::Gaps), Knob::LookAhead);
        assert_eq!(first(Symptom::Waiting), Knob::Adaptive);
        assert_eq!(first(Symptom::EncoderFull), Knob::Passes);
        assert_eq!(suspects(Symptom::ProcessorFull, &EncoderSettings::defaults(Enc::X264))[0].0, Knob::Preset);
        assert!(suspects(Symptom::None, &heavy()).is_empty());
        // What isn't switched on can't be it.
        assert!(suspects(Symptom::Stutter, &EncoderSettings { lookahead: false, ..heavy() }).iter().all(|s| s.0 != Knob::LookAhead));
    }

    #[test]
    fn taking_away_always_ends_and_stays_valid() {
        for encoder in Enc::ALL {
            for &rate_control in encoder.rate_controls() {
                for knob in Knob::ALL {
                    let mut s = EncoderSettings { rate_control, lookahead: true, ..EncoderSettings::defaults(encoder) };
                    for i in 0.. {
                        assert!(i < 40, "{encoder:?} {rate_control:?} {knob:?}");
                        let Some(next) = knob.relax(&s) else { break };
                        assert_eq!(Knob::between(&s, &next), [knob]);
                        let mut clean = next.clone();
                        clean.sanitize();
                        assert_eq!(clean, next);
                        s = next;
                    }
                }
            }
        }
    }

    #[test]
    fn quality_stays_between_16_and_24() {
        assert_eq!((quality_range(Enc::NvencH264), quality_range(Enc::X264)), ((16, 24), (16, 24)));
        assert_eq!(quality_range(Enc::NvencAv1), (19, 29), "the same on AV1's longer scale");
        let coarsest = EncoderSettings { cqp: 24, ..heavy() };
        assert!(Knob::Bits.relax(&coarsest).is_none());
        // Somebody's own extreme comes back into the range.
        assert_eq!(Knob::Bits.relax(&EncoderSettings { cqp: 5, ..heavy() }).unwrap().cqp, 16);
        for e in Enc::ALL.into_iter().filter(|e| e.is_hardware()) {
            let (s, (fine, coarse)) = (EncoderSettings::defaults(e), quality_range(e));
            assert!((fine..=coarse).contains(&s.cqp) && (fine..=coarse).contains(&s.target_quality), "{e:?}: the start is inside");
        }
    }

    #[test]
    fn a_limit_needs_a_mode_with_a_ceiling() {
        let mode = |k| mode_with_ceiling(&EncoderCaps::full(k)).unwrap();
        assert_eq!((mode(Enc::NvencH264), mode(Enc::AmfHevc)), (RateControl::Cqvbr, RateControl::Cqvbr));
        assert_eq!((mode(Enc::QsvH264), mode(Enc::X264)), (RateControl::Vbr, RateControl::Vbr));
        assert_eq!(quality_modes(&EncoderCaps::full(Enc::NvencH264), false), [RateControl::Cqp, RateControl::Cqvbr]);
    }
}
