//! Test My Game: the same stretch of a game without and with the recording, one after the other, and what differs.
//!
//! Only the course of the test. It is told what happens and says what is to be done, without any Windows in it.

use super::paint::{span, Color, Row, Size, Span, DIM, WHITE};
use super::stats::{Pc, Recording, Rolling, Stutters};
use super::{wrapped, GREEN, ORANGE, RED};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const COUNTDOWN: Duration = Duration::from_secs(5);
/// Frames, or the recorder, have to come within this time.
const PATIENCE: Duration = Duration::from_secs(30);
/// The game may be left for so long.
const AWAY: Duration = Duration::from_secs(90);
/// A difference smaller than this is as likely chance, in percent.
const CHANCE: f64 = 2.0;

/// How far a test is, for LuxReplay's window, which is another process.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub enum Status {
    /// For Windows' permission, and the first figures.
    Waiting,
    /// It starts with this key.
    Ready(String),
    Running,
    Done,
    Failed(String),
}

impl Status {
    fn path() -> PathBuf {
        crate::config::dir().join("test-status.json")
    }

    pub fn save(&self) {
        if let Ok(text) = serde_json::to_string(self) {
            let _ = std::fs::write(Status::path(), text);
        }
    }

    pub fn load() -> Option<Status> {
        serde_json::from_str(&std::fs::read_to_string(Status::path()).ok()?).ok()
    }

    /// The result of a test is there, and nobody has seen it in LuxReplay's window yet.
    pub fn unseen() -> bool {
        let age = std::fs::metadata(Status::path()).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        age.is_some_and(|a| a < UNSEEN) && Status::load() == Some(Status::Done)
    }

    pub fn forget() {
        let _ = std::fs::remove_file(Status::path());
    }
}

/// After that, a result isn't news any more.
const UNSEEN: Duration = Duration::from_secs(3600);

/// Nobody plays twice this much alike, in percent: something else sets the frame rate.
const LIMITED: f64 = 0.2;

/// One half of a test.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug, Default)]
pub struct Figures {
    pub fps: f64,
    pub low: Option<f64>,
    pub low01: Option<f64>,
    pub stutters: u32,
    pub longest_ms: f64,
    pub gpu_percent: Option<f64>,
    pub encoder_percent: Option<f64>,
    pub cpu_percent: Option<f64>,
    /// Of the replay's frames.
    pub lost_percent: Option<f64>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Report {
    pub game: String,
    pub when: String,
    /// Of each half.
    pub seconds: u32,
    pub recording: Vec<String>,
    pub without: Figures,
    pub with: Figures,
}

impl Report {
    fn path() -> PathBuf {
        crate::config::dir().join("last-test.json")
    }

    pub fn save(&self) {
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(Report::path(), text);
        }
    }

    /// The last one.
    pub fn load() -> Option<Report> {
        serde_json::from_str(&std::fs::read_to_string(Report::path()).ok()?).ok()
    }

    /// Percent of the frame rate.
    fn change(&self) -> f64 {
        (self.with.fps / self.without.fps - 1.0) * 100.0
    }

    pub fn verdict(&self) -> String {
        let (c, rates) = (self.change(), format!("{:.0} FPS without, {:.0} with", self.without.fps, self.with.fps));
        if c.abs() < LIMITED {
            format!("Both halves ran at the same {:.0} FPS. Your game probably has a frame rate limit or V-Sync, which hides what recording costs. Turn it off and test again.", self.with.fps)
        } else if c.abs() < CHANCE {
            format!("Recording makes no clear difference to the frame rate: {rates}.")
        } else if c < 0.0 {
            format!("Recording costs {:.0}% of the frame rate: {rates}.", -c)
        } else {
            format!("It ran {c:.0}% faster with recording ({rates}), so the two halves weren't alike. Try again and do the same in both.")
        }
    }

    /// The lines with figures, for a window.
    pub fn table(&self) -> Vec<[String; 4]> {
        self.rows("").into_iter().filter_map(|r| if let Row::Cells(c) = r { Some(c.map(|s| s.text)) } else { None }).collect()
    }

    pub fn rows(&self, close: &str) -> Vec<Row> {
        let small = |t: &str, c: Color| span(t, Size::Small, c);
        let text = |v: Option<f64>, unit: &str| v.map_or("-".into(), |v| format!("{v:.0}{unit}"));
        let (a, b) = (&self.without, &self.with);
        let rate = |name: &str, a: Option<f64>, b: Option<f64>| {
            let change = a.zip(b).filter(|(a, _)| *a > 0.0).map(|(a, b)| (b / a - 1.0) * 100.0);
            let color = match change {
                Some(c) if c >= CHANCE => GREEN,
                Some(c) if c <= -CHANCE => RED,
                _ => DIM,
            };
            Row::Cells([small(name, DIM), span(text(a, ""), Size::Normal, WHITE), span(text(b, ""), Size::Normal, WHITE), small(&change.map_or(String::new(), |c| format!("{c:+.0}%")), color)])
        };
        let points = |name: &str, a: Option<f64>, b: Option<f64>, unit: &str, colored: bool| {
            let change = a.zip(b).map(|(a, b)| b.round() - a.round());
            let color = match change {
                Some(c) if colored && c > 0.0 => RED,
                Some(c) if colored && c < 0.0 => GREEN,
                _ => DIM,
            };
            Row::Cells([small(name, DIM), span(text(a, unit), Size::Normal, WHITE), span(text(b, unit), Size::Normal, WHITE), small(&change.map_or(String::new(), |c| if c == 0.0 { "same".into() } else { format!("{c:+.0}{unit}") }), color)])
        };
        let mut rows = vec![
            Row::Text(vec![span("Test My Game", Size::Normal, WHITE)], vec![small(&format!("{} s each", self.seconds), DIM)]),
            Row::Line,
            Row::Cells([small("", DIM), small("Not recording", DIM), small("Recording", DIM), small("Difference", DIM)]),
            rate("Average FPS", Some(a.fps), Some(b.fps)),
            rate("1% low", a.low, b.low),
            rate("0.1% low", a.low01, b.low01),
            points("Micro stutters", Some(a.stutters as f64), Some(b.stutters as f64), "", true),
            points("Longest frame", Some(a.longest_ms), Some(b.longest_ms), " ms", true),
            points("GPU 3D", a.gpu_percent, b.gpu_percent, "%", false),
            points("GPU encoder", a.encoder_percent, b.encoder_percent, "%", false),
            points("CPU", a.cpu_percent, b.cpu_percent, "%", false),
            Row::Line,
        ];
        let line = |t: &str, c: Color| Row::Text(vec![small(t, c)], Vec::new());
        rows.extend(wrapped(&self.verdict()).iter().map(|l| line(l, WHITE)));
        if let Some(lost) = b.lost_percent.filter(|l| *l >= 0.05) {
            rows.push(line(&format!("{lost:.1}% of the replay's frames were lost."), RED));
        }
        if !close.is_empty() {
            rows.push(Row::Line);
            rows.push(Row::Text(vec![span("Done! Now close your game", Size::Normal, GREEN)], Vec::new()));
            rows.push(Row::Text(vec![span("and go back to LuxReplay.", Size::Normal, GREEN)], Vec::new()));
            rows.push(line(&format!("{close} only hides this message."), DIM));
        }
        rows
    }
}

/// What the test needs from the rest of the program.
#[derive(PartialEq, Debug)]
pub enum Do {
    Record,
    Show(Box<Report>),
    /// It can't go on, because of this.
    GiveUp(String),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Step {
    /// For the recorder to have stopped or started, and the first frames.
    Wait,
    Countdown(Instant),
    Measure,
}

pub struct Trial {
    /// The process of the game.
    pub game: u32,
    name: String,
    seconds: u32,
    /// The second half.
    recording: bool,
    step: Step,
    since: Instant,
    /// The recorder is as this half needs it.
    ready: bool,
    frames_come: bool,
    away: Option<Instant>,
    /// Seconds that don't count, after coming back to the game.
    skip: u32,
    rolling: Rolling,
    stutters: Stutters,
    longest: f32,
    without: Figures,
    details: Vec<String>,
    /// What was last asked of `tick`, to see whether there is something new to draw.
    drawn: Option<(Step, bool, u64)>,
}

impl Trial {
    pub fn new(game: u32, name: String, seconds: u32, now: Instant) -> Trial {
        Trial {
            game,
            name,
            seconds,
            recording: false,
            step: Step::Wait,
            since: now,
            ready: false,
            frames_come: false,
            away: None,
            skip: 0,
            rolling: Rolling::new(seconds, seconds),
            stutters: Stutters::default(),
            longest: 0.0,
            without: Figures::default(),
            details: Vec::new(),
            drawn: None,
        }
    }

    /// The recorder has ended.
    pub fn stopped(&mut self) {
        if !self.recording {
            self.ready = true;
        }
    }

    /// What is being recorded; empty if nothing is.
    pub fn records(&mut self, details: &[String]) -> Option<Do> {
        if !self.recording {
            return None;
        }
        if self.step == Step::Measure && details != self.details {
            return Some(Do::GiveUp("The recording was interrupted during the test.".into()));
        }
        self.ready = !details.is_empty();
        self.details = details.to_vec();
        None
    }

    /// To be called often. `here`: the game is in front.
    pub fn tick(&mut self, now: Instant, here: bool) -> Option<Do> {
        if !here {
            let away = *self.away.get_or_insert(now);
            self.skip = 2;
            return (now - away > AWAY).then(|| Do::GiveUp("The test was cancelled because the game wasn't in front.".into()));
        }
        if let Some(away) = self.away.take() {
            self.since += now - away;
            if let Step::Countdown(_) = self.step {
                self.step = Step::Countdown(now + COUNTDOWN);
            }
        }
        match self.step {
            Step::Wait if self.ready && self.frames_come => self.step = Step::Countdown(now + COUNTDOWN),
            Step::Wait if now - self.since > PATIENCE => {
                return Some(Do::GiveUp(match (self.ready, self.recording) {
                    (false, true) => "The recording didn't start, so there is nothing to compare. LuxReplay's window says why.",
                    (false, false) => "The recording could not be stopped.",
                    _ => "No frames could be measured in this game.",
                }.into()));
            }
            Step::Countdown(end) if now >= end => self.step = Step::Measure,
            _ => {}
        }
        None
    }

    /// A complete second with the game in front.
    pub fn second(&mut self, frames: Vec<f32>, pc: Pc, recording: Option<Recording>, now: Instant) -> Option<Do> {
        self.frames_come |= frames.len() >= 5;
        if self.step != Step::Measure {
            self.skip = 0; // the countdown has started anew instead
            return None;
        }
        if self.skip > 0 {
            self.skip -= 1;
            return None;
        }
        for f in &frames {
            self.stutters.push(*f);
            self.longest = self.longest.max(*f);
        }
        self.rolling.push(frames, pc, recording);
        if self.rolling.len() < self.seconds as usize {
            return None;
        }
        let s = self.rolling.summary();
        let Some(g) = s.game else { return Some(Do::GiveUp("Too few frames could be measured in this game.".into())) };
        let figures = Figures {
            fps: g.average,
            low: g.low,
            low01: g.low01,
            stutters: self.stutters.total,
            longest_ms: self.longest as f64,
            gpu_percent: s.pc.gpu,
            encoder_percent: s.pc.encoder,
            cpu_percent: s.pc.cpu,
            lost_percent: s.lost_percent,
        };
        if self.recording {
            return Some(Do::Show(Box::new(Report { game: self.name.clone(), when: String::new(), seconds: self.seconds, recording: self.details.clone(), without: self.without, with: figures })));
        }
        self.without = figures;
        (self.recording, self.ready, self.step, self.since) = (true, false, Step::Wait, now);
        self.rolling.clear();
        (self.stutters, self.longest) = (Stutters::default(), 0.0);
        Some(Do::Record)
    }

    pub fn measuring(&self) -> bool {
        self.step == Step::Measure
    }

    fn left(&self, now: Instant) -> u64 {
        match self.step {
            Step::Wait | Step::Measure => 0,
            Step::Countdown(end) => end.saturating_duration_since(now).as_millis().div_ceil(1000) as u64,
        }
    }

    /// Whether `rows` would say something else than the last time.
    pub fn changed(&mut self, now: Instant) -> bool {
        let state = Some((self.step, self.recording, self.left(now)));
        std::mem::replace(&mut self.drawn, state) != state
    }

    pub fn rows(&self, now: Instant, cancel: &str) -> Vec<Row> {
        let small = |t: &str, c: Color| Row::Text(vec![span(t, Size::Small, c)], Vec::new());
        let half: Vec<Span> = vec![span(if self.recording { "2 of 2: recording" } else { "1 of 2: not recording" }, Size::Small, DIM)];
        let mut rows = vec![Row::Text(vec![span("Test My Game", Size::Normal, WHITE)], half)];
        let left = self.left(now);
        match self.step {
            Step::Wait if !self.ready => rows.push(small(if self.recording { "Halfway done. Starting the recording..." } else { "Pausing the recording..." }, DIM)),
            Step::Wait => rows.push(small("One moment...", DIM)),
            Step::Countdown(_) => {
                rows.push(Row::Text(vec![span(format!("{left}"), Size::Big, ORANGE)], Vec::new()));
                rows.push(small(if self.recording { "Recording is on. Do the same again." } else { "Get ready to move around in your game." }, WHITE));
                rows.push(small(&format!("This disappears for {} s. Keep moving until it is back.", self.seconds), WHITE));
            }
            Step::Measure => {} // nothing is shown
        }
        if !cancel.is_empty() {
            rows.push(small(&format!("{cancel} cancels the test."), DIM));
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(1);

    fn pc(gpu: f64) -> Pc {
        Pc { gpu: Some(gpu), ..Default::default() }
    }

    /// Goes on second by second until something is to be done.
    fn play(t: &mut Trial, now: &mut Instant, ms: f32) -> (u32, Do) {
        for n in 1..200 {
            *now += S;
            if let Some(d) = t.tick(*now, true).or_else(|| t.second(vec![ms; (1000.0 / ms) as usize], pc(50.0), Some(Recording { frames: 60.0, lost: 0.0, mbps: None }), *now)) {
                return (n, d);
            }
        }
        panic!("it never ends");
    }

    #[test]
    fn both_halves_are_measured_for_the_same_time_and_compared() {
        let mut now = Instant::now();
        let mut t = Trial::new(7, "game.exe".into(), 10, now);
        t.stopped();
        let (n, d) = play(&mut t, &mut now, 10.0);
        assert_eq!(d, Do::Record);
        assert!((15..=18).contains(&n), "5 s to get ready and 10 s measured, not {n}");
        t.stopped(); // says nothing any more
        assert_eq!(t.tick(now + S, true), None);
        assert!(!t.ready);
        t.records(&["NVENC".into()]);
        let (n, d) = play(&mut t, &mut now, 12.5);
        assert!((15..=18).contains(&n));
        let Do::Show(r) = d else { panic!("{d:?}") };
        assert_eq!((r.without.fps.round(), r.with.fps.round(), r.recording.len()), (100.0, 80.0, 1));
        assert!(r.verdict().contains("costs 20%"), "{}", r.verdict());
        assert!(!r.rows("F7").is_empty());
    }

    #[test]
    fn time_outside_the_game_does_not_count() {
        let mut now = Instant::now();
        let mut t = Trial::new(7, String::new(), 10, now);
        t.stopped();
        t.second(vec![10.0; 100], pc(1.0), None, now);
        t.tick(now, true);
        assert!(matches!(t.step, Step::Countdown(_)));
        now += S * 4;
        assert_eq!(t.tick(now, false), None);
        now += S * 30;
        t.tick(now, true);
        assert_eq!(t.left(now), 5, "the countdown starts anew");
        assert_eq!(t.tick(now, false), None);
        assert!(matches!(t.tick(now + AWAY + S, false), Some(Do::GiveUp(_))));
    }

    #[test]
    fn it_gives_up_when_something_is_missing() {
        let now = Instant::now();
        let gives_up = |t: &mut Trial, part: &str| match t.tick(now + PATIENCE + S, true) {
            Some(Do::GiveUp(why)) => assert!(why.contains(part), "{why}"),
            other => panic!("{other:?}"),
        };
        let mut t = Trial::new(7, String::new(), 10, now);
        gives_up(&mut t, "could not be stopped");
        t.stopped();
        gives_up(&mut t, "No frames");
        let mut t = Trial::new(7, String::new(), 10, now);
        (t.recording, t.frames_come) = (true, true);
        gives_up(&mut t, "didn't start");
        t.records(&["A".into()]);
        t.step = Step::Measure;
        assert_eq!(t.records(&["A".into()]), None);
        assert!(matches!(t.records(&[]), Some(Do::GiveUp(_))), "the recorder ended");
    }

    #[test]
    fn small_differences_are_called_chance() {
        let f = |fps| Figures { fps, ..Default::default() };
        let r = |b| Report { game: String::new(), when: String::new(), seconds: 30, recording: vec![], without: f(100.0), with: f(b) }.verdict();
        assert!(r(100.1).contains("limit") && r(99.0).contains("no clear difference") && r(90.0).contains("costs 10%") && r(110.0).contains("weren't alike"));
    }
}
