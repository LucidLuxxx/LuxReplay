//! What Windows can tell about the recorder and the PC from outside: the figures Task Manager shows.
//! Runs in the terminal's process, so the recorder isn't slowed down by being measured.

use super::link::Fact;
use std::collections::HashMap;
use std::time::Instant;
use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter1, IDXGIDevice, IDXGIFactory1, DXGI_ADAPTER_DESC1, DXGI_ADAPTER_FLAG_SOFTWARE,
};
use windows::Win32::System::Performance::*;
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{GetProcessTimes, GetSystemTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

/// All percentages are 0 to 100. None = Windows doesn't say.
#[derive(Clone, Copy, Debug, Default)]
pub struct Reading {
    pub app_cpu: Option<f64>,
    pub app_ram_mb: Option<f64>,
    pub app_vram_mb: Option<f64>,
    pub app_encoder: Option<f64>,
    pub app_3d: Option<f64>,
    pub app_video: Option<f64>,
    pub pc_cpu: Option<f64>,
    pub pc_ram: Option<f64>,
    pub ram_total_mb: Option<f64>,
    pub vram: Option<Vram>,
    pub pc_encoder: Option<f64>,
    pub pc_3d: Option<f64>,
}

/// The dedicated memory of the graphics card LuxReplay uses, or of the biggest one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vram {
    pub app_mb: f64,
    pub used_mb: f64,
    pub total_mb: f64,
}

pub struct Meter {
    pid: u32,
    process: Option<HANDLE>,
    query: PDH_HQUERY,
    engines: Option<PDH_HCOUNTER>,
    memory: Option<PDH_HCOUNTER>,
    card_memory: Option<PDH_HCOUNTER>,
    cards: Vec<Card>,
    times: Option<Times>,
    at: Instant,
    last: Reading,
}

#[derive(Clone, Copy)]
struct Times {
    app: u64,
    idle: u64,
    /// All processors together, idle time included.
    total: u64,
}

struct Card {
    /// "luid_0x00000000_0x0000c5d4_", as in the names of the counters
    id: String,
    total_mb: f64,
}

/// The graphics cards, without Windows' software renderer.
fn adapters() -> Vec<(IDXGIAdapter1, DXGI_ADAPTER_DESC1)> {
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else { return Vec::new() };
        (0..)
            .map_while(|i| factory.EnumAdapters1(i).ok())
            .filter_map(|a| a.GetDesc1().ok().map(|d| (a, d)))
            .filter(|(_, d)| d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0)
            .collect()
    }
}

fn cards() -> Vec<Card> {
    let card = |d: &DXGI_ADAPTER_DESC1| Card {
        id: format!("luid_0x{:08x}_0x{:08x}_", d.AdapterLuid.HighPart, d.AdapterLuid.LowPart),
        total_mb: d.DedicatedVideoMemory as f64 / 1_048_576.0,
    };
    adapters().iter().map(|(_, d)| card(d)).filter(|c| c.total_mb > 0.0).collect()
}

/// `used`: all programs per card. `processes`: per program and card. Both in bytes.
fn vram(cards: &[Card], used: &[(String, f64)], processes: &[(String, f64)], pid: u32) -> Option<Vram> {
    let sum = |values: &[(String, f64)], card: &Card, pid: Option<u32>| {
        let of_card = values.iter().filter(|(n, _)| n.to_ascii_lowercase().contains(&card.id) && (pid.is_none() || pid_of(n) == pid));
        of_card.map(|x| x.1).sum::<f64>() / 1_048_576.0
    };
    if used.is_empty() {
        return None;
    }
    let all = cards.iter().map(|c| Vram { app_mb: sum(processes, c, Some(pid)), used_mb: sum(used, c, None), total_mb: c.total_mb });
    all.max_by(|a, b| a.app_mb.total_cmp(&b.app_mb).then(a.total_mb.total_cmp(&b.total_mb)))
}

fn ticks(t: FILETIME) -> u64 {
    (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64
}

impl Meter {
    pub fn new(pid: u32) -> Meter {
        unsafe {
            let mut query = PDH_HQUERY::default();
            let open = PdhOpenQueryW(PCWSTR::null(), 0, &mut query) == 0;
            let add = |path: PCWSTR| {
                let mut c = PDH_HCOUNTER::default();
                (open && PdhAddEnglishCounterW(query, path, 0, &mut c) == 0).then_some(c)
            };
            let mut m = Meter {
                pid,
                process: OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok(),
                engines: add(w!("\\GPU Engine(*)\\Utilization Percentage")),
                memory: add(w!("\\GPU Process Memory(*)\\Dedicated Usage")),
                card_memory: add(w!("\\GPU Adapter Memory(*)\\Dedicated Usage")),
                cards: cards(),
                query,
                times: None,
                at: Instant::now(),
                last: Reading::default(),
            };
            m.times = m.read_times();
            PdhCollectQueryData(query);
            m
        }
    }

    fn read_times(&self) -> Option<Times> {
        let (mut created, mut exited, mut kernel, mut user) = Default::default();
        let (mut idle, mut all_kernel, mut all_user) = Default::default();
        unsafe {
            GetProcessTimes(self.process?, &mut created, &mut exited, &mut kernel, &mut user).ok()?;
            GetSystemTimes(Some(&mut idle), Some(&mut all_kernel), Some(&mut all_user)).ok()?;
        }
        // Windows counts idle time as kernel time.
        Some(Times { app: ticks(kernel) + ticks(user), idle: ticks(idle), total: ticks(all_kernel) + ticks(all_user) })
    }

    /// Averages since the previous call. Called again too soon it repeats the last answer.
    pub fn read(&mut self) -> Reading {
        if self.at.elapsed().as_millis() < 500 {
            return self.last;
        }
        self.at = Instant::now();
        let mut r = Reading::default();
        let now = self.read_times();
        if let (Some(a), Some(b)) = (self.times, now) {
            let total = b.total.saturating_sub(a.total).max(1) as f64;
            r.app_cpu = Some(b.app.saturating_sub(a.app) as f64 / total * 100.0);
            r.pc_cpu = Some((1.0 - b.idle.saturating_sub(a.idle) as f64 / total).clamp(0.0, 1.0) * 100.0);
        }
        self.times = now;
        unsafe {
            let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
            let mut mem = PROCESS_MEMORY_COUNTERS { cb: size, ..Default::default() };
            if self.process.is_some_and(|p| K32GetProcessMemoryInfo(p, &mut mem, size).as_bool()) {
                r.app_ram_mb = Some(mem.WorkingSetSize as f64 / 1_048_576.0);
            }
            let mut all = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
            if GlobalMemoryStatusEx(&mut all).is_ok() {
                r.pc_ram = Some(all.dwMemoryLoad as f64);
                r.ram_total_mb = Some(all.ullTotalPhys as f64 / 1_048_576.0);
            }
            if PdhCollectQueryData(self.query) == 0 {
                let engines = self.engines.map(|c| values(c)).unwrap_or_default();
                if !engines.is_empty() {
                    let use_of = |pid, kind| Some(engine_use(&engines, pid, kind));
                    r.app_encoder = use_of(Some(self.pid), Kind::Encoder);
                    r.app_3d = use_of(Some(self.pid), Kind::Graphics);
                    r.app_video = use_of(Some(self.pid), Kind::VideoProcessing);
                    r.pc_encoder = use_of(None, Kind::Encoder);
                    r.pc_3d = use_of(None, Kind::Graphics);
                }
                let memory = self.memory.map(|c| values(c)).unwrap_or_default();
                let mine: Vec<f64> = memory.iter().filter(|(n, _)| pid_of(n) == Some(self.pid)).map(|x| x.1).collect();
                if !mine.is_empty() {
                    r.app_vram_mb = Some(mine.iter().sum::<f64>() / 1_048_576.0);
                }
                let used = self.card_memory.map(|c| values(c)).unwrap_or_default();
                r.vram = vram(&self.cards, &used, &memory, self.pid);
            }
        }
        self.last = r;
        r
    }
}

impl Drop for Meter {
    fn drop(&mut self) {
        unsafe {
            PdhCloseQuery(self.query);
            if let Some(p) = self.process {
                let _ = CloseHandle(p);
            }
        }
    }
}

/// All instances of a counter with their names.
unsafe fn values(counter: PDH_HCOUNTER) -> Vec<(String, f64)> {
    let (mut bytes, mut count) = (0u32, 0u32);
    if PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, None) != PDH_MORE_DATA {
        return Vec::new();
    }
    // The names are stored behind the items, hence the size in bytes.
    let item = std::mem::size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
    let mut items = vec![PDH_FMT_COUNTERVALUE_ITEM_W::default(); (bytes as usize).div_ceil(item)];
    if PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, Some(items.as_mut_ptr())) != 0 {
        return Vec::new();
    }
    items
        .iter()
        .take(count as usize)
        .filter(|i| i.FmtValue.CStatus == PDH_CSTATUS_VALID_DATA || i.FmtValue.CStatus == PDH_CSTATUS_NEW_DATA)
        .filter_map(|i| Some((i.szName.to_string().ok()?, i.FmtValue.Anonymous.doubleValue)))
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Graphics,
    Encoder,
    VideoProcessing,
    Other,
}

/// "pid_1234_luid_0x00000000_0x0000C5D4_phys_0_eng_5_engtype_VideoEncode"
fn kind_of(name: &str) -> Kind {
    let kind = name.rsplit("engtype_").next().unwrap_or("").to_ascii_lowercase().replace(' ', "");
    if kind.starts_with("3d") {
        Kind::Graphics
    } else if kind.contains("encode") || kind.contains("codec") {
        Kind::Encoder // newer AMD drivers have one "Video Codec" engine for both directions
    } else if kind.contains("videoprocessing") {
        Kind::VideoProcessing
    } else {
        Kind::Other
    }
}

fn pid_of(name: &str) -> Option<u32> {
    name.strip_prefix("pid_")?.split('_').next()?.parse().ok()
}

/// The busiest engine of this kind, like Task Manager: a GPU can have several, and the use of one
/// engine is the sum over all processes (or one).
fn engine_use(values: &[(String, f64)], pid: Option<u32>, kind: Kind) -> f64 {
    let mut engines: HashMap<&str, f64> = HashMap::new();
    for (name, v) in values {
        if kind_of(name) == kind && (pid.is_none() || pid_of(name) == pid) {
            let engine = name.split_once("_luid_").map_or(name.as_str(), |x| x.1);
            *engines.entry(engine).or_default() += v;
        }
    }
    engines.into_values().fold(0.0, f64::max).min(100.0)
}

/// The hardware and Windows version, for the report.
pub fn pc_facts() -> Vec<Fact> {
    let mut out = Vec::new();
    let mut add = |name: &str, value: String| out.push(Fact { name: name.into(), value });
    let threads = std::thread::available_parallelism().map_or(0, |n| n.get());
    let cpu = registry(w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"), w!("ProcessorNameString")).unwrap_or("unknown".into());
    add("Processor", format!("{} ({threads} threads)", cpu.trim()));
    add("Memory", format!("{} MB", crate::system::ram_mb()));
    let version = w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion");
    let build = registry(version, w!("CurrentBuildNumber")).unwrap_or_default();
    let name = if build.parse::<u32>().is_ok_and(|b| b >= 22000) { "Windows 11" } else { "Windows 10" };
    add("System", format!("{name} {} (build {build})", registry(version, w!("DisplayVersion")).unwrap_or_default()));
    for (a, d) in adapters() {
        let end = d.Description.iter().position(|&c| c == 0).unwrap_or(d.Description.len());
        let driver = unsafe { a.CheckInterfaceSupport(&IDXGIDevice::IID) }.map_or("unknown".to_string(), |v| {
            format!("{}.{}.{}.{}", v >> 48 & 0xFFFF, v >> 32 & 0xFFFF, v >> 16 & 0xFFFF, v & 0xFFFF)
        });
        let name = String::from_utf16_lossy(&d.Description[..end]);
        add("Graphics card", format!("{name}, {} MB, driver {driver}", d.DedicatedVideoMemory / 1_048_576));
    }
    for m in crate::capture::monitor_entries() {
        let primary = if m.primary { ", primary" } else { "" };
        let hdr = if m.hdr_capable { ", HDR capable" } else { "" };
        add(&format!("Monitor {}", m.number), format!("{} {}x{} at {} Hz{primary}{hdr}", m.name, m.width, m.height, m.refresh_hz));
    }
    out
}

fn registry(key: PCWSTR, value: PCWSTR) -> Option<String> {
    let mut buf = [0u16; 256];
    let mut bytes = std::mem::size_of_val(&buf) as u32;
    let r = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key, value, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut bytes)) };
    let end = buf.iter().position(|&c| c == 0)?;
    (r.0 == 0).then(|| String::from_utf16_lossy(&buf[..end]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engines_are_added_up_like_in_task_manager() {
        let v = |pid: u32, eng: u32, kind: &str, x: f64| (format!("pid_{pid}_luid_0x0_0xC5D4_phys_0_eng_{eng}_engtype_{kind}"), x);
        let all = [v(1, 0, "3D", 40.0), v(2, 0, "3D", 30.0), v(2, 1, "3D", 50.0), v(1, 5, "VideoEncode", 8.0), v(2, 6, "Video Codec 0", 3.0), v(1, 7, "Copy", 99.0)];
        assert_eq!(engine_use(&all, None, Kind::Graphics), 70.0);
        assert_eq!(engine_use(&all, Some(2), Kind::Graphics), 50.0);
        assert_eq!(engine_use(&all, None, Kind::Encoder), 8.0);
        assert_eq!(engine_use(&all, Some(2), Kind::Encoder), 3.0);
        assert_eq!(engine_use(&all, Some(12), Kind::Encoder), 0.0);
    }

    #[test]
    fn video_memory_is_that_of_the_card_in_use() {
        const MB: f64 = 1_048_576.0;
        let card = |luid: &str, total_mb| Card { id: format!("luid_0x00000000_{luid}_"), total_mb };
        let cards = [card("0x0000c5d4", 8000.0), card("0x0000aaaa", 12000.0)];
        let used = [("luid_0x00000000_0x0000C5D4_phys_0".to_string(), 3000.0 * MB), ("luid_0x00000000_0x0000AAAA_phys_0".to_string(), 500.0 * MB)];
        let mine = [("pid_7_luid_0x00000000_0x0000C5D4_phys_0".to_string(), 200.0 * MB), ("pid_8_luid_0x00000000_0x0000AAAA_phys_0".to_string(), 400.0 * MB)];
        let v = |pid| vram(&cards, &used, &mine, pid);
        assert_eq!(v(7), Some(Vram { app_mb: 200.0, used_mb: 3000.0, total_mb: 8000.0 }));
        assert_eq!(v(9), Some(Vram { app_mb: 0.0, used_mb: 500.0, total_mb: 12000.0 }), "the biggest one");
        assert_eq!(vram(&cards, &[], &mine, 7), None);
        assert_eq!(vram(&[], &used, &mine, 7), None);
    }

    #[test]
    fn measures_this_process() {
        let mut m = Meter::new(std::process::id());
        let t = Instant::now();
        let mut x = 0u64;
        while t.elapsed().as_millis() < 700 {
            x = std::hint::black_box(x + 1); // keeps one processor busy
        }
        let r = m.read();
        eprintln!("{r:?}\n{:#?}", pc_facts());
        assert!(r.app_cpu.unwrap() > 0.5 && r.app_cpu.unwrap() <= 100.0, "{r:?}");
        assert!(r.app_cpu.unwrap() <= r.pc_cpu.unwrap() + 5.0, "{r:?}");
        assert!(r.app_ram_mb.unwrap() > 1.0 && r.pc_ram.unwrap() > 1.0);
        assert!(pc_facts().iter().any(|f| f.name == "Processor" && !f.value.contains("unknown")));
    }
}
