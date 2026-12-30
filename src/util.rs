//! Small helpers: local time and file names.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LocalTime {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
    pub millis: u16,
}

#[cfg(windows)]
pub fn local_now() -> LocalTime {
    use windows::Win32::System::SystemInformation::GetLocalTime;
    let t = unsafe { GetLocalTime() };
    LocalTime {
        year: t.wYear,
        month: t.wMonth,
        day: t.wDay,
        hour: t.wHour,
        minute: t.wMinute,
        second: t.wSecond,
        millis: t.wMilliseconds,
    }
}

#[cfg(not(windows))]
pub fn local_now() -> LocalTime {
    LocalTime { year: 1970, month: 1, day: 1, ..Default::default() }
}

impl LocalTime {
    /// "<prefix> 2026-12-19 00-45-12" (no characters Windows forbids in file names)
    pub fn file_stem(&self, prefix: &str) -> String {
        format!(
            "{prefix} {:04}-{:02}-{:02} {:02}-{:02}-{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }

    pub fn clock(&self) -> String {
        format!("{:02}:{:02}:{:02}.{:03}", self.hour, self.minute, self.second, self.millis)
    }
}

/// "1:30", "5:00"
pub fn fmt_mmss(secs: u32) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// A path that doesn't exist yet: "LuxReplay ... .mp4", then "LuxReplay ... (2).mp4", ...
pub fn unique_path(dir: &std::path::Path, stem: &str, ext: &str) -> std::path::PathBuf {
    let first = dir.join(format!("{stem}.{ext}"));
    if !first.exists() {
        return first;
    }
    for n in 2.. {
        let p = dir.join(format!("{stem} ({n}).{ext}"));
        if !p.exists() {
            return p;
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        let t = LocalTime { year: 2026, month: 12, day: 9, hour: 0, minute: 5, second: 7, millis: 42 };
        assert_eq!(t.file_stem("LuxReplay"), "LuxReplay 2026-12-09 00-05-07");
        assert_eq!(t.clock(), "00:05:07.042");
        assert_eq!(fmt_mmss(90), "1:30");
        assert_eq!(fmt_mmss(300), "5:00");
    }
}
