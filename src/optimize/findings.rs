//! What the test found out, in words: how the recommended settings did, what was to blame when something went wrong,
//! where the limit is, and what each setting is worth on this PC. The figures were measured; what a setting does and why
//! it costs something comes from knowledge.rs.

use super::knowledge::{about_mode, on_scale, quality_range, Knob, LEVELS};
use super::looks::Look;
use super::plan::Finding;
use super::search::{Change, Tried};
use super::study::{effort_name, rate_name, Lab};
use crate::encopts::*;

pub struct Story<'a> {
    pub lab: Option<&'a Lab>,
    pub changes: &'a [Change],
    /// The recommended settings, which the test began with.
    pub begin: Option<&'a Tried>,
    /// The finest settings that were recorded.
    pub top: Option<&'a Tried>,
    pub looks: &'a dyn Fn(&EncoderSettings) -> Option<Look>,
    pub fps: u32,
    pub encoder: VideoEncoderKind,
}

pub fn all(story: &Story) -> Vec<Finding> {
    let mut list = Vec::new();
    list.extend(story.begin.map(beginning));
    list.extend(story.changes.iter().filter(|c| c.from.s.encoder == story.encoder).map(|c| change(c, story.fps)));
    list.extend(limit(story));
    if let Some(lab) = story.lab {
        list.extend([Knob::LookAhead, Knob::Adaptive, Knob::Passes].into_iter().filter_map(|k| option(lab, k, story.fps)));
        list.extend(presets(lab));
        list.extend(quality(lab));
        list.extend(rate_controls(lab));
    }
    list.push(not_tested(story.encoder));
    list
}

/// "the game loses 3.1% of its fps, encoder 30% busy, 80 Mbps"
fn figures(t: &Tried) -> String {
    let m = &t.measured;
    if let Some(e) = &m.failed {
        return format!("did not work: {e}");
    }
    let mut text = format!("the game loses {:.1}% of its fps", t.cost);
    text += &m.encoder.map_or(String::new(), |e| format!(", encoder {e:.0}% busy"));
    text += &format!(", {:.0} Mbps", m.mbps);
    for (share, what) in [(m.lost, "lost"), (m.repeated, "repeated")] {
        if share >= 0.005 {
            text += &format!(", {:.0}% of the frames {what}", share * 100.0);
        }
    }
    text
}

fn beginning(t: &Tried) -> Finding {
    Finding {
        title: if t.ok() { "LuxReplay's recommended default settings run well on this PC.".into() } else { "LuxReplay's recommended default settings are too much for this PC.".into() },
        data: format!("{}, {}: {}.", rate_name(&t.s), effort_name(&t.s), figures(t)),
        meaning: if t.ok() { "So the test looked for a better picture from there.".into() } else { format!("The reason: {}. So the test looked for what causes it.", t.judged.why) },
    }
}

fn change(c: &Change, fps: u32) -> Finding {
    let names: Vec<&str> = c.knobs.iter().map(|k| k.name()).collect();
    let what = names.iter().enumerate().map(|(i, n)| if i == 0 { n.to_string() } else { n.to_lowercase() }).collect::<Vec<_>>().join(" and ");
    let many = c.knobs.len() > 1;
    let off = c.knobs.iter().all(|k| k.is_on(&c.from.s) && !k.is_on(&c.to.s));
    let place = if c.from.demanding { " in a demanding game" } else { "" };
    let mut meaning = format!("What went wrong{place}: {}. Suspected because {}.", c.from.judged.why, c.why);
    let title = if c.cured() {
        if let [knob] = c.knobs[..] {
            meaning += &format!(" {}", knob.about(&c.from.s, fps));
        }
        format!("{what} {} to blame. {}, it runs well.", if many { "were" } else { "was" }, if many { "With less of them" } else if off { "Without it" } else { "Turned down" })
    } else if c.helped() {
        meaning += if off { " Switching it off helped, but not enough by itself." } else { " Less of it helped, but not enough by itself." };
        format!("{what} {} a part of the problem.", if many { "were" } else { "was" })
    } else {
        meaning += " It made no clear difference, so it was put back.";
        format!("{what} {} not to blame.", if many { "were" } else { "was" })
    };
    Finding { title, data: format!("Before ({}, {}): {}. After ({}, {}): {}.", rate_name(&c.from.s), effort_name(&c.from.s), figures(&c.from), rate_name(&c.to.s), effort_name(&c.to.s), figures(&c.to)), meaning }
}

/// How far can the quality go up?
fn limit(story: &Story) -> Option<Finding> {
    let (top, begin) = (story.top?, story.begin?);
    let like = |t: &Tried| (story.looks)(&t.s).map_or(String::new(), |l| format!(", {:.1}% like the original", l.ssim * 100.0));
    let row = |t: &Tried| format!("{}, {}: {}{}", rate_name(&t.s), effort_name(&t.s), figures(t), like(t));
    Some(Finding {
        title: if top.ok() { "Even the finest settings of the test run well, so performance isn't what limits your quality.".into() } else { "The finest settings are too much: there is a limit between them and the recommended default settings.".into() },
        data: format!("{}. {}.", row(begin), row(top)),
        meaning: if top.ok() { "What is lighter runs too, so nothing in between had to be recorded. The choice only depends on how much space the better picture is worth.".into() } else { format!("With them, {}.", top.judged.why) },
    })
}

fn option(lab: &Lab, knob: Knob, fps: u32) -> Option<Finding> {
    let (start, base) = &lab.start;
    let (other, look) = lab.efforts.iter().find(|e| Knob::between(&e.0, start) == [knob])?;
    // From the lighter to the heavier one.
    let heavier = knob.relax(other).is_some_and(|s| s == *start);
    let (off, on, with) = if heavier { (base, look, other) } else { (look, base, start) };
    let (gain, work) = (lab.saves(off, on), on.ms / off.ms);
    let name = knob.name();
    let title = match gain {
        g if g >= 2.0 => format!("{name} saves about {g:.0}% of the space for the same picture."),
        g if g <= -2.0 => format!("{name} takes about {:.0}% more space for the same picture.", -g),
        _ => format!("{name} hardly changes the picture here."),
    };
    let cost = match work {
        w if w > 1.05 => format!("It takes the encoder {:.0}% more work.", (w - 1.0) * 100.0),
        w if w < 0.95 => format!("It even takes {:.0}% of the encoder's work away.", (1.0 - w) * 100.0),
        _ => "It is no extra work for the encoder.".into(),
    };
    let eyes = if knob == Knob::Adaptive && gain < 2.0 { " The comparison counts pixels, not what eyes notice, so it underrates this one." } else { "" };
    Some(Finding { title, data: format!("With {}: {:.2} against {:.2} ms per frame, {:.1}% against {:.1}% like the original, {:.0} against {:.0} Mbps.", rate_name(with), on.ms, off.ms, on.ssim * 100.0, off.ssim * 100.0, on.kbps / 1000.0, off.kbps / 1000.0), meaning: format!("{cost} {}{eyes}", knob.about(with, fps)) })
}

fn presets(lab: &Lab) -> Option<Finding> {
    let (start, base) = &lab.start;
    let list = start.encoder.presets();
    let of = |p: &str| if p == start.preset { Some(base) } else { lab.efforts.iter().find(|e| e.0.preset == p).map(|e| &e.1) };
    let name = |p: &Choice| p.1.split(':').next().unwrap_or(p.1).to_string();
    let rows: Vec<(String, &Look)> = list.iter().filter_map(|p| Some((name(p), of(p.0)?))).collect();
    let ((light, first), (heavy, last)) = (rows.first()?, rows.last()?);
    if rows.len() < 2 {
        return None;
    }
    let gain = lab.saves(first, last);
    // The lightest one that is as good as the best.
    let most = rows.iter().map(|r| lab.saves(first, r.1)).fold(0.0, f64::max);
    let (enough, look) = rows.iter().find(|r| lab.saves(first, r.1) >= most - 0.5)?;
    let data = rows.iter().map(|(n, l)| format!("{n} {:+.1}%, {:.2} ms per frame", lab.saves(first, l), l.ms)).collect::<Vec<_>>().join("; ");
    Some(Finding {
        title: if most < 2.0 { "All presets look about the same.".into() } else if enough != heavy { format!("Presets above {enough} bring nothing here. It saves {:.0}% of the space compared with {light}, for {:.1} times the work.", lab.saves(first, look), look.ms / first.ms) } else { format!("Preset {heavy} saves {gain:.0}% of the space compared with {light}, for {:.1} times the work.", last.ms / first.ms) },
        data: format!("Space saved for the same picture: {data}."),
        meaning: Knob::Preset.about(start, 60),
    })
}

/// What each level from 16 to 24 looks like and takes.
fn quality(lab: &Lab) -> Option<Finding> {
    let (start, _) = &lab.start;
    let f = fields(start.encoder, start.rate_control);
    if f.bitrate {
        return None;
    }
    let level = |s: &EncoderSettings| if f.cqp { s.cqp } else { s.target_quality };
    let mut rows: Vec<_> = lab.levels.iter().filter(|l| l.0.rate_control == start.rate_control && LEVELS.iter().any(|&q| on_scale(start.encoder, q) == level(&l.0))).collect();
    rows.sort_by_key(|r| level(&r.0));
    let (fine, coarse) = (rows.first()?, rows.last()?);
    if rows.len() < 2 {
        return None;
    }
    let data = rows.iter().map(|(s, l)| format!("{}: {:.1}% like the original, {:.0} Mbps", level(s), l.ssim * 100.0, l.kbps / 1000.0)).collect::<Vec<_>>().join("; ");
    Some(Finding {
        title: format!("Quality {} takes {:.1} times the space of {}.", level(&fine.0), fine.1.kbps / coarse.1.kbps, level(&coarse.0)),
        data: format!("{}. {data}.", start.rate_control.label()),
        meaning: format!("{} Lower than {} grows files for a difference that nobody sees, and higher than {} looks visibly worse, so neither was tested.", Knob::Bits.about(start, 60), level(&fine.0), level(&coarse.0)),
    })
}

fn rate_controls(lab: &Lab) -> Option<Finding> {
    let (start, base) = &lab.start;
    let near = |l: &&(EncoderSettings, Look)| (l.1.kbps / base.kbps).log2().abs();
    // The one of the other kind whose size comes closest, so that only the way differs.
    let other = lab.levels.iter().filter(|l| l.0.rate_control != start.rate_control).min_by(|a, b| near(a).total_cmp(&near(b)));
    let Some((s, l)) = other else {
        return Some(Finding { title: format!("{} suits this best.", start.rate_control.label()), data: rate_name(start), meaning: about_mode(start.rate_control).into() });
    };
    let gain = lab.saves(base, l);
    let (a, b) = (start.rate_control.label(), s.rate_control.label());
    Some(Finding {
        title: match gain {
            g if g > 3.0 => format!("{b} makes more of the same space than {a}."),
            g if g < -3.0 => format!("{a} makes more of the same space than {b}."),
            _ => format!("{a} and {b} look the same at the same size."),
        },
        data: format!("{}: {:.0} Mbps, {:.1}% like the original, {:.2} ms per frame. {}: {:.0} Mbps, {:.1}%, {:.2} ms.", rate_name(start), base.kbps / 1000.0, base.ssim * 100.0, base.ms, rate_name(s), l.kbps / 1000.0, l.ssim * 100.0, l.ms),
        meaning: format!("{} {}", about_mode(start.rate_control), about_mode(s.rate_control)),
    })
}

fn not_tested(encoder: VideoEncoderKind) -> Finding {
    Finding {
        title: "Not tested, to save time.".into(),
        data: format!("Other encoders than {}, quality outside {} to {}, lossless, constant bitrate, Ultra High Quality tuning, B-frames, keyframe interval and profile.", encoder.label(), quality_range(encoder).0, quality_range(encoder).1),
        meaning: "Your answer about sharing decides the encoder. The other settings either don't change how a game runs, or are known to be a bad choice for recording games.".into(),
    }
}
