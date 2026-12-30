//! The bars and graphs of the live panel: text, but with background colours.
//!
//! Only uses characters that every console font has: Consolas lacks the finer block characters. Bars
//! and the tops of graphs fill the lower half of their row, which leaves a gap to the row above.

use std::collections::VecDeque;
use std::fmt::Write;

/// LuxReplay's own share, everything else in use, and what is free. The first two can also be told
/// apart by colour-blind people, unlike most greens and oranges.
const APP: Rgb = Rgb(24, 168, 134);
const OTHERS: Rgb = Rgb(226, 112, 31);
const FREE: Rgb = Rgb(56, 56, 56);
const BAD: Rgb = Rgb(240, 70, 80);
const RESET: &str = "\x1b[0m";

/// Seconds a graph shows, one per column; no bar is wider either.
pub const HISTORY: usize = 60;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Rgb(u8, u8, u8);

impl Rgb {
    fn text(self) -> String {
        format!("\x1b[38;2;{};{};{}m", self.0, self.1, self.2)
    }

    fn back(self) -> String {
        format!("\x1b[48;2;{};{};{}m", self.0, self.1, self.2)
    }
}

pub fn legend() -> String {
    let item = |c: Rgb, name: &str| format!("{}▄▄{RESET} {name}", c.text());
    format!("{}   {}   {}", item(APP, "LuxReplay"), item(OTHERS, "other programs"), item(FREE, "free"))
}

/// LuxReplay's share, then what other programs use, then what is free. `used` includes `app`; both
/// are parts of 1.
pub fn bar(width: usize, app: f64, used: f64) -> String {
    let steps = |v: f64| {
        let v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        // a little is not nothing
        ((v * width as f64).round() as usize).max((v >= 0.0005) as usize)
    };
    let app = steps(app);
    let used = steps(used).max(app);
    let mut o = String::new();
    for (color, n) in [(APP, app), (OTHERS, used - app), (FREE, width - used)] {
        if n > 0 {
            let _ = write!(o, "{}{}", color.text(), "▄".repeat(n));
        }
    }
    o + RESET
}

/// What the graphs show of one second.
#[derive(Clone, Copy, Debug, Default)]
pub struct Moment {
    pub fps: Option<f64>,
    pub mbps: Option<f64>,
    pub lost: bool,
}

/// Half rows a graph can fill.
const LEVELS: usize = 5;

/// The rows of a graph from top to bottom, newest second on the right. `top` is the value at full height.
pub fn graph(width: usize, moments: &VecDeque<Moment>, top: f64, value: impl Fn(&Moment) -> Option<f64>) -> [String; 3] {
    let shown = moments.len().min(width);
    let columns: Vec<(usize, Rgb)> = std::iter::repeat_n((0, APP), width - shown)
        .chain(moments.iter().skip(moments.len() - shown).map(|m| {
            let v = value(m).filter(|v| *v > 0.0 && top > 0.0);
            let level = v.map_or(0, |v| ((v / top * LEVELS as f64).round() as usize).clamp(1, LEVELS));
            (level, if m.lost { BAD } else { APP })
        }))
        .collect();
    [4, 2, 0].map(|below| {
        let highest = below + 1 == LEVELS;
        let mut o = if highest { String::new() } else { FREE.back() };
        let mut before = None;
        for &(level, color) in &columns {
            let filled = level.saturating_sub(below).min(2);
            let (c, color) = match filled {
                0 if highest => ('▄', FREE),
                0 => (' ', color),
                1 => ('▄', color),
                _ => ('█', color),
            };
            if c != ' ' && before != Some(color) {
                o.push_str(&color.text());
                before = Some(color);
            }
            o.push(c);
        }
        o + RESET
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many columns have each colour: (LuxReplay, others, free).
    fn columns(bar: &str) -> (usize, usize, usize) {
        let of = |c: Rgb| bar.split(&c.text()).nth(1).map_or(0, |s| s.chars().take_while(|&c| c == '▄').count());
        (of(APP), of(OTHERS), of(FREE))
    }

    #[test]
    fn a_bar_shows_the_shares() {
        assert_eq!(columns(&bar(40, 0.25, 0.5)), (10, 10, 20));
        assert_eq!(columns(&bar(40, 0.0, 0.0)), (0, 0, 40));
        assert_eq!(columns(&bar(40, 0.001, 0.5)), (1, 19, 20), "a small share can still be seen");
        assert_eq!(columns(&bar(40, 0.3, 0.1)), (12, 0, 28), "figures of slightly different moments");
        assert_eq!(columns(&bar(40, 7.0, f64::NAN)), (40, 0, 0));
    }

    #[test]
    fn a_graph_ends_with_the_newest_second() {
        let at = |fps, lost| Moment { fps, mbps: None, lost };
        let all = VecDeque::from([at(Some(60.0), false), at(None, false), at(Some(1.0), false), at(Some(36.0), true), at(Some(60.0), false)]);
        let cells = |row: &str| row.split('\x1b').skip(1).map(|p| p.split_once('m').unwrap().1).collect::<String>();
        let rows = graph(6, &all, 60.0, |m| m.fps);
        assert_eq!(rows.each_ref().map(|r| cells(r)), ["▄▄▄▄▄▄", " █  ▄█", " █ ▄██"]);
        assert_eq!(rows[0].matches(&APP.text()).count(), 2, "only the full seconds reach the top: {:?}", rows[0]);
        assert!(rows[1..].iter().all(|r| r.contains(&BAD.text()) && r.ends_with(RESET)));
        assert_eq!(cells(&graph(2, &all, 60.0, |m| m.fps)[1]), "▄█", "no room for the older ones");
        assert_eq!(cells(&graph(2, &all, 0.0, |m| m.mbps)[2]), "  ");
    }
}
