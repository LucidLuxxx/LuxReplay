//! What goes on around a measurement: how the graphics card is doing, and whether other programs got in the way.
//!
//! Everything comes from Windows itself or from the driver that is there anyway; nothing needs administrator
//! rights or another program. Whatever a PC doesn't tell is None, never an error.
//!   * Clock, temperature and power: the graphics kernel (D3DKMT), the same for every vendor. Task Manager reads these.
//!   * The memory's load and the reasons for a slowdown: nvml.dll, which comes with NVIDIA's driver.
//!   * Other programs: the processor time of every process, and Windows' performance counters for the graphics card.

use super::plan::Card;
use std::collections::HashMap;
use std::ffi::c_void;
use std::time::Instant;
use windows::core::{s, w, PCSTR, PCWSTR};
use windows::Wdk::Graphics::Direct3D::*;
use windows::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation};
use windows::Win32::Foundation::UNICODE_STRING;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::Performance::*;

// ---- the graphics card --------------------------------------------------------------------------

/// The card at one moment.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sample {
    clock_mhz: Option<f64>,
    temperature: Option<f64>,
    power: Option<f64>,
    memory_busy: Option<f64>,
    /// Why it runs slower than it could, if something is wrong.
    slowed: Option<&'static str>,
}

/// The card that draws the game.
pub struct Sensors {
    kernel: Option<Kernel>,
    nvidia: Option<Nvidia>,
}

impl Sensors {
    pub fn new() -> Sensors {
        let kernel = Kernel::open();
        let nvidia = kernel.as_ref().filter(|k| k.vendor == NVIDIA).and_then(|k| Nvidia::open(k.address()?));
        Sensors { kernel, nvidia }
    }

    pub fn read(&self) -> Sample {
        let mut s = self.kernel.as_ref().map(Kernel::read).unwrap_or_default();
        if let Some(n) = &self.nvidia {
            s.memory_busy = n.memory_busy().or(s.memory_busy);
            s.slowed = n.slowed().or(s.slowed);
        }
        s
    }
}

/// A stretch of measurements, one sample per second. `busy_3d` is in percent. None when nothing at all is known.
pub fn summary(samples: &[Sample], busy_3d: &[f64]) -> Option<Card> {
    let average = |values: Vec<f64>| (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64);
    let of = |f: fn(&Sample) -> Option<f64>| average(samples.iter().filter_map(f).collect());
    // Drivers also report a slowdown for a moment whenever the clock changes, so one sample alone means nothing.
    let slowed: Vec<&str> = samples.iter().filter_map(|s| s.slowed).collect();
    let lasting = slowed.len() >= 2 && slowed.len() * 4 >= samples.len();
    let card = Card {
        clock_mhz: of(|s| s.clock_mhz),
        temperature: of(|s| s.temperature),
        power: of(|s| s.power),
        memory_busy: of(|s| s.memory_busy),
        busy_3d: average(busy_3d.to_vec()),
        throttled: slowed.last().filter(|_| lasting).map(|s| s.to_string()),
    };
    (card != Card::default()).then_some(card)
}

const NVIDIA: u32 = 0x10DE;

struct Kernel {
    adapter: u32,
    vendor: u32,
    /// The number of the engine that draws.
    node: u32,
    /// The highest temperature the card allows itself and the most its memory can move; 0 = it doesn't say.
    limits: D3DKMT_ADAPTER_PERFDATACAPS,
}

impl Kernel {
    fn open() -> Option<Kernel> {
        unsafe {
            let desc = super::scene::adapter().ok()?.GetDesc1().ok()?;
            let mut open = D3DKMT_OPENADAPTERFROMLUID { AdapterLuid: desc.AdapterLuid, ..Default::default() };
            if D3DKMTOpenAdapterFromLuid(&mut open).0 != 0 {
                return None;
            }
            let mut k = Kernel { adapter: open.hAdapter, vendor: desc.VendorId, node: 0, limits: Default::default() };
            k.limits = k.ask(KMTQAITYPE_ADAPTERPERFDATA_CAPS, Default::default()).unwrap_or_default();
            // It is the first one on every card seen so far, but nothing promises that.
            let draws = |&node: &u32| {
                let question = D3DKMT_NODEMETADATA { NodeOrdinalAndAdapterIndex: node, ..Default::default() };
                k.ask(KMTQAITYPE_NODEMETADATA, question).is_some_and(|a| { a.NodeData.EngineType } == DXGK_ENGINE_TYPE_3D)
            };
            k.node = (0..32).find(draws).unwrap_or(0);
            Some(k)
        }
    }

    /// The answer is written over the question.
    fn ask<T>(&self, kind: KMTQUERYADAPTERINFOTYPE, mut data: T) -> Option<T> {
        let mut q = D3DKMT_QUERYADAPTERINFO {
            hAdapter: self.adapter,
            Type: kind,
            pPrivateDriverData: &mut data as *mut T as *mut c_void,
            PrivateDriverDataSize: std::mem::size_of::<T>() as u32,
        };
        (unsafe { D3DKMTQueryAdapterInfo(&mut q) }.0 == 0).then_some(data)
    }

    fn address(&self) -> Option<D3DKMT_ADAPTERADDRESS> {
        self.ask(KMTQAITYPE_ADAPTERADDRESS, Default::default())
    }

    fn read(&self) -> Sample {
        let node = self.ask(KMTQAITYPE_NODEPERFDATA, D3DKMT_NODE_PERFDATA { NodeOrdinal: self.node, ..Default::default() }).unwrap_or_default();
        let card = self.ask(KMTQAITYPE_ADAPTERPERFDATA, D3DKMT_ADAPTER_PERFDATA::default()).unwrap_or_default();
        convert(&node, &card, &self.limits)
    }
}

impl Drop for Kernel {
    fn drop(&mut self) {
        unsafe {
            let _ = D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: self.adapter });
        }
    }
}

/// Drivers fill in 0 for what they don't know.
fn convert(node: &D3DKMT_NODE_PERFDATA, card: &D3DKMT_ADAPTER_PERFDATA, limits: &D3DKMT_ADAPTER_PERFDATACAPS) -> Sample {
    let known = |v: f64| (v > 0.0).then_some(v);
    Sample {
        clock_mhz: known(node.Frequency as f64 / 1e6),
        temperature: known(card.Temperature as f64 / 10.0), // both in tenths
        power: known(card.Power as f64 / 10.0),
        memory_busy: known(card.MemoryBandwidth as f64 / limits.MaxMemoryBandwidth.max(1) as f64 * 100.0).filter(|&v| limits.MaxMemoryBandwidth > 0 && v <= 100.0),
        slowed: (limits.TemperatureMax > 0 && card.Temperature >= limits.TemperatureMax).then_some(TOO_HOT),
    }
}

const TOO_HOT: &str = "the graphics card is too hot";

/// Why NVIDIA's driver holds the clock down. Only what shouldn't happen counts: nearly every card runs into its ordinary
/// power limit in a demanding game, and the clock is low as well while there is little to do.
fn wrong(reasons: u64) -> Option<&'static str> {
    const HARDWARE: u64 = 0x08; // heat, the power supply, or too much current
    const HEAT_SOFTWARE: u64 = 0x20;
    const HEAT_HARDWARE: u64 = 0x40;
    const POWER_BRAKE: u64 = 0x80;
    if reasons & (HEAT_SOFTWARE | HEAT_HARDWARE) != 0 {
        Some(TOO_HOT)
    } else if reasons & POWER_BRAKE != 0 {
        Some("the power supply told the graphics card to slow down")
    } else if reasons & HARDWARE != 0 {
        Some("the graphics card slowed down to protect itself")
    } else {
        None
    }
}

type Device = *mut c_void;

struct Nvidia {
    device: Device,
    utilization: Option<unsafe extern "C" fn(Device, *mut [u32; 2]) -> i32>,
    reasons: Option<unsafe extern "C" fn(Device, *mut u64) -> i32>,
    shutdown: Option<unsafe extern "C" fn() -> i32>,
}

impl Nvidia {
    fn open(at: D3DKMT_ADAPTERADDRESS) -> Option<Nvidia> {
        unsafe {
            // Only from Windows' own folder, where the driver puts it: elsewhere it could be anybody's.
            let library = LoadLibraryExW(w!("nvml.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let find = |name: PCSTR| GetProcAddress(library, name);
            // (All of these are functions of C with just these parameters, see nvml.h.)
            let init: unsafe extern "C" fn() -> i32 = std::mem::transmute(find(s!("nvmlInit_v2"))?);
            let by_address: unsafe extern "C" fn(*const u8, *mut Device) -> i32 = std::mem::transmute(find(s!("nvmlDeviceGetHandleByPciBusId_v2"))?);
            if init() != 0 {
                return None;
            }
            let mut n = Nvidia {
                device: std::ptr::null_mut(),
                utilization: std::mem::transmute(find(s!("nvmlDeviceGetUtilizationRates"))),
                // Renamed in newer drivers.
                reasons: std::mem::transmute(find(s!("nvmlDeviceGetCurrentClocksEventReasons")).or_else(|| find(s!("nvmlDeviceGetCurrentClocksThrottleReasons")))),
                shutdown: std::mem::transmute(find(s!("nvmlShutdown"))),
            };
            let address = format!("00000000:{:02X}:{:02X}.{:X}\0", at.BusNumber, at.DeviceNumber, at.FunctionNumber);
            (by_address(address.as_ptr(), &mut n.device) == 0).then_some(n)
        }
    }

    fn memory_busy(&self) -> Option<f64> {
        let mut percent = [0; 2]; // the card, its memory
        (unsafe { self.utilization?(self.device, &mut percent) } == 0).then_some(percent[1] as f64)
    }

    fn slowed(&self) -> Option<&'static str> {
        let mut reasons = 0;
        (unsafe { self.reasons?(self.device, &mut reasons) } == 0).then(|| wrong(reasons))?
    }
}

impl Drop for Nvidia {
    fn drop(&mut self) {
        if let Some(f) = self.shutdown {
            unsafe { f() };
        }
    }
}

// ---- other programs -----------------------------------------------------------------------------

/// What all programs that don't belong to the test did for a second.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Load {
    /// Percent of the whole processor, and of the part of the graphics card that draws.
    pub cpu: f64,
    pub gpu: f64,
    /// Percent of a video encoder.
    pub encoder: f64,
    /// Which program took the most of each.
    busiest: [Option<String>; 3],
}

struct Process {
    name: String,
    /// Processor time so far, in 100 ns.
    time: u64,
}

pub struct Others {
    before: HashMap<u32, Process>,
    at: Instant,
    query: PDH_HQUERY,
    engines: Option<PDH_HCOUNTER>,
    /// The name of LuxReplay's program: recorder, game and Settings are all the same file.
    own: String,
}

impl Others {
    pub fn new() -> Others {
        let own = std::env::current_exe().ok().and_then(|p| Some(p.file_name()?.to_string_lossy().into_owned())).unwrap_or_default();
        unsafe {
            let (mut query, mut counter) = (PDH_HQUERY::default(), PDH_HCOUNTER::default());
            let open = PdhOpenQueryW(PCWSTR::null(), 0, &mut query) == 0;
            let there = open && PdhAddEnglishCounterW(query, w!("\\GPU Engine(*)\\Utilization Percentage"), 0, &mut counter) == 0;
            PdhCollectQueryData(query);
            Others { before: processes(), at: Instant::now(), query, engines: there.then_some(counter), own }
        }
    }

    /// Averages since the previous call.
    pub fn read(&mut self) -> Load {
        let now = processes();
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        let time = self.at.elapsed().as_secs_f64() * 1e7 * cores as f64;
        self.at = Instant::now();
        let engines = match self.engines {
            Some(c) if unsafe { PdhCollectQueryData(self.query) } == 0 => unsafe { values(c) },
            _ => Vec::new(),
        };
        let load = load(&self.before, &now, time, &engines, &self.own);
        self.before = now;
        load
    }

    /// The name of a program that was running at the last look.
    pub fn name(&self, pid: u32) -> Option<&str> {
        self.before.get(&pid).map(|p| p.name.as_str())
    }

    pub fn is_own(&self, pid: u32) -> bool {
        pid == std::process::id() || self.name(pid).is_some_and(|n| n.eq_ignore_ascii_case(&self.own))
    }
}

impl Drop for Others {
    fn drop(&mut self) {
        unsafe {
            PdhCloseQuery(self.query);
        }
    }
}

/// These work on behalf of the recording: Windows' own processes copy the picture (dwm) and mix the sound (audiodg).
/// More work for them is what recording costs, not a disturbance.
const HELPERS: [&str; 3] = ["dwm.exe", "audiodg.exe", "csrss.exe"];

/// `time`: how much processor time there was, in 100 ns. `engines`: as Windows names them, in percent.
fn load(before: &HashMap<u32, Process>, now: &HashMap<u32, Process>, time: f64, engines: &[(String, f64)], own: &str) -> Load {
    // 0 is the idle time, and 4 the kernel, which works for everybody.
    let other = |pid: u32| pid != 0 && pid != 4 && now.get(&pid).is_none_or(|p| !p.name.eq_ignore_ascii_case(own) && !HELPERS.iter().any(|h| p.name.eq_ignore_ascii_case(h)));
    let used = now.iter().filter(|(pid, _)| other(**pid)).map(|(pid, p)| {
        // (A number can belong to a new program by now.)
        let old = before.get(pid).filter(|b| b.name == p.name).map_or(0, |b| b.time);
        (*pid, (p.time.saturating_sub(old) as f64 / time.max(1.0) * 100.0).min(100.0))
    });
    let name = |pid: u32| now.get(&pid).map(|p| p.name.clone());
    let used: Vec<(u32, f64)> = used.collect();
    let top = |list: &[(u32, f64)]| list.iter().filter(|u| u.1 > 0.0).max_by(|a, b| a.1.total_cmp(&b.1)).and_then(|u| name(u.0));
    // The busiest engine of a kind, as in Task Manager.
    let engine = |kinds: &[&str]| {
        let mut each: HashMap<&str, Vec<(u32, f64)>> = HashMap::new();
        for (instance, percent) in engines {
            let Some((pid, engine)) = instance.strip_prefix("pid_").and_then(|r| r.split_once('_')) else { continue };
            let kind = engine.rsplit("engtype_").next().unwrap_or("").to_ascii_lowercase();
            let Some(pid) = pid.parse().ok().filter(|&p| other(p)) else { continue };
            if kinds.iter().any(|k| kind.contains(k)) {
                each.entry(engine).or_default().push((pid, *percent));
            }
        }
        let sum = |v: &Vec<(u32, f64)>| v.iter().map(|x| x.1).sum::<f64>();
        let most = each.into_values().max_by(|a, b| sum(a).total_cmp(&sum(b))).unwrap_or_default();
        (sum(&most).min(100.0), top(&most))
    };
    let ((gpu, on_gpu), (encoder, encodes)) = (engine(&["3d", "compute"]), engine(&["encode", "codec"]));
    Load { cpu: used.iter().map(|u| u.1).sum::<f64>().min(100.0), gpu, encoder, busiest: [top(&used), on_gpu, encodes] }
}

/// What others usually take: the middle of these seconds.
pub fn usual(seconds: &[Load]) -> [f64; 3] {
    let middle = |f: fn(&Load) -> f64| {
        let mut v: Vec<f64> = seconds.iter().map(f).collect();
        v.sort_by(f64::total_cmp);
        v.get(v.len() / 2).copied().unwrap_or(0.0)
    };
    [middle(|l| l.cpu), middle(|l| l.gpu), middle(|l| l.encoder)]
}

/// Did another program do so much more than `before` that the figures of these seconds can't be compared? A steady load
/// is there with and without recording, and cancels out.
pub fn disturbance(seconds: &[Load], before: Option<[f64; 3]>) -> Option<String> {
    /// More than usual, in percentage points: on average, and in a single second.
    const LIMITS: [(f64, f64, &str); 3] = [(10.0, 25.0, "the processor"), (5.0, 12.0, "the graphics card"), (5.0, 12.0, "the video encoder")];
    let before = before.unwrap_or_else(|| usual(seconds));
    LIMITS.iter().enumerate().find_map(|(i, &(on_average, at_once, what))| {
        let more = |l: &Load| [l.cpu, l.gpu, l.encoder][i] - before[i];
        let worst = seconds.iter().max_by(|a, b| more(a).total_cmp(&more(b)))?;
        let average = seconds.iter().map(more).sum::<f64>() / seconds.len() as f64;
        (average > on_average || more(worst) > at_once).then(|| {
            let who = worst.busiest[i].as_deref().unwrap_or("another program");
            format!("{who} was using {what} (up to {:.0}%, before it was {:.0}%)", more(worst) + before[i], before[i])
        })
    })
}

/// The beginning of what Windows writes for each process; the rest differs between versions.
#[repr(C)]
struct Entry {
    next: u32,
    threads: u32,
    memory: [u64; 2],
    cycles: u64,
    created: i64,
    user: u64,
    kernel: u64,
    name: UNICODE_STRING,
    priority: i32,
    pid: usize,
}

/// Every process with its processor time. Unlike opening them one by one it also shows those of the system, and it
/// takes only a millisecond or two.
fn processes() -> HashMap<u32, Process> {
    let mut out = HashMap::new();
    let mut buffer = vec![0u64; 64 * 1024];
    for _ in 0..4 {
        let (bytes, mut needed) = (buffer.len() * 8, 0);
        let status = unsafe { NtQuerySystemInformation(SystemProcessInformation, buffer.as_mut_ptr() as *mut c_void, bytes as u32, &mut needed) };
        if status.0 == 0 {
            break;
        }
        if (needed as usize) <= bytes {
            return out;
        }
        buffer = vec![0u64; needed as usize / 8 + 8 * 1024]; // new ones may start meanwhile
    }
    let bytes = buffer.len() * 8;
    let mut at = 0;
    while at + std::mem::size_of::<Entry>() <= bytes {
        // Entries are aligned to 8 bytes, and the names lie in the same buffer.
        let e = unsafe { &*((buffer.as_ptr() as *const u8).add(at) as *const Entry) };
        let name = if e.name.Buffer.is_null() { String::new() } else { String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(e.name.Buffer.0, e.name.Length as usize / 2) }) };
        out.insert(e.pid as u32, Process { name, time: e.user + e.kernel });
        if e.next == 0 {
            break;
        }
        at += e.next as usize;
    }
    out
}

/// All instances of a counter with their names.
unsafe fn values(counter: PDH_HCOUNTER) -> Vec<(String, f64)> {
    let (mut bytes, mut count) = (0u32, 0u32);
    if PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, None) != PDH_MORE_DATA {
        return Vec::new();
    }
    // The names are stored behind the items, hence the size in bytes.
    let mut items = vec![PDH_FMT_COUNTERVALUE_ITEM_W::default(); (bytes as usize).div_ceil(std::mem::size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>())];
    if PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, Some(items.as_mut_ptr())) != 0 {
        return Vec::new();
    }
    let valid = items.iter().take(count as usize).filter(|i| i.FmtValue.CStatus == PDH_CSTATUS_VALID_DATA || i.FmtValue.CStatus == PDH_CSTATUS_NEW_DATA);
    valid.filter_map(|i| Some((i.szName.to_string().ok()?, i.FmtValue.Anonymous.doubleValue))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_power_limit_is_normal_but_heat_is_not() {
        for normal in [0x0, 0x1, 0x2, 0x4, 0x10, 0x100, 0x4 | 0x1] {
            assert_eq!(wrong(normal), None, "{normal:#x}");
        }
        assert_eq!(wrong(0x20 | 0x4), Some(TOO_HOT));
        assert_eq!(wrong(0x40 | 0x8), Some(TOO_HOT));
        assert!(wrong(0x80).is_some() && wrong(0x8).is_some());
    }

    #[test]
    fn what_a_driver_does_not_know_stays_unknown() {
        let none = convert(&Default::default(), &Default::default(), &Default::default());
        assert_eq!(none, Sample::default());
        assert_eq!(summary(&[none; 5], &[]), None);
        let node = D3DKMT_NODE_PERFDATA { Frequency: 1_860_000_000, ..Default::default() };
        let card = D3DKMT_ADAPTER_PERFDATA { Temperature: 713, Power: 985, MemoryBandwidth: 30, ..Default::default() };
        let limits = D3DKMT_ADAPTER_PERFDATACAPS { MaxMemoryBandwidth: 120, TemperatureMax: 930, ..Default::default() };
        let s = convert(&node, &card, &limits);
        assert_eq!(s, Sample { clock_mhz: Some(1860.0), temperature: Some(71.3), power: Some(98.5), memory_busy: Some(25.0), slowed: None });
        let hot = convert(&node, &D3DKMT_ADAPTER_PERFDATA { Temperature: 930, ..card }, &limits);
        assert_eq!(hot.slowed, Some(TOO_HOT));
    }

    #[test]
    fn a_slowdown_has_to_last() {
        let (fine, slow) = (Sample { clock_mhz: Some(1000.0), ..Sample::default() }, Sample { clock_mhz: Some(500.0), slowed: Some(TOO_HOT), ..Sample::default() });
        let c = summary(&[fine, fine, slow, fine], &[90.0, 100.0]).unwrap();
        assert_eq!((c.throttled, c.clock_mhz, c.busy_3d, c.power), (None, Some(875.0), Some(95.0), None));
        assert_eq!(summary(&[fine, slow, slow, fine], &[]).unwrap().throttled.as_deref(), Some(TOO_HOT));
    }

    fn running(list: &[(u32, &str, u64)]) -> HashMap<u32, Process> {
        list.iter().map(|&(pid, name, time)| (pid, Process { name: name.into(), time })).collect()
    }

    #[test]
    fn the_test_itself_is_no_disturbance() {
        let names = [(0, ""), (4, "System"), (7, "LuxReplay.exe"), (8, "luxreplay.exe"), (9, "dwm.exe"), (20, "chrome.exe"), (21, "chrome.exe"), (30, "Claude.exe")];
        let times = [900, 50, 40, 300, 20, 100, 10, 50];
        let before = running(&names.map(|(pid, n)| (pid, n, 1000)));
        let now = running(&std::array::from_fn::<_, 8, _>(|i| (names[i].0, names[i].1, 1000 + times[i])));
        let e = |pid: u32, engine: u32, kind: &str, v: f64| (format!("pid_{pid}_luid_0x0_0xC5D4_phys_0_eng_{engine}_engtype_{kind}"), v);
        let engines = [e(7, 0, "3D", 5.0), e(8, 0, "3D", 80.0), e(9, 0, "3D", 6.0), e(20, 0, "3D", 3.0), e(30, 0, "3D", 4.0), e(30, 1, "Compute_0", 5.0), e(7, 5, "VideoEncode", 40.0), e(20, 5, "VideoEncode", 2.0), e(20, 9, "Copy", 99.0)];
        let l = load(&before, &now, 2000.0, &engines, "LuxReplay.exe");
        assert_eq!((l.cpu, l.gpu, l.encoder), (8.0, 7.0, 2.0));
        assert_eq!(l.busiest, [Some("chrome.exe".into()), Some("Claude.exe".into()), Some("chrome.exe".into())]);
        // A program that has just started brings its time along; one with a number that was used before doesn't confuse.
        let l = load(&running(&[(20, "old.exe", 5000)]), &running(&[(20, "new.exe", 100)]), 1000.0, &[], "LuxReplay.exe");
        assert_eq!(l.cpu, 10.0);
    }

    #[test]
    fn a_steady_load_cancels_out_but_a_sudden_one_disturbs() {
        let l = |cpu: f64, gpu: f64| Load { cpu, gpu, encoder: 0.0, busiest: [Some("chrome.exe".into()), Some("Claude.exe".into()), None] };
        let steady = vec![l(20.0, 8.0); 6];
        assert_eq!(disturbance(&steady, Some(usual(&steady))), None);
        assert_eq!(disturbance(&steady, None), None);
        assert_eq!(disturbance(&[], None), None);
        let mut spike = steady.clone();
        spike[3] = l(50.0, 8.0);
        assert_eq!(disturbance(&spike, None).unwrap(), "chrome.exe was using the processor (up to 50%, before it was 20%)");
        let more = vec![l(21.0, 14.0); 6];
        assert!(disturbance(&more, Some(usual(&steady))).unwrap().starts_with("Claude.exe was using the graphics card"));
        assert_eq!(disturbance(&steady, Some(usual(&more))), None, "less than before is fine");
    }

    /// Only that reading works, and that whatever is there makes sense. Other programs may be using the card.
    #[test]
    fn the_sensors_of_this_pc_can_be_read() {
        let (sensors, mut others) = (Sensors::new(), Others::new());
        let t = Instant::now();
        while t.elapsed().as_millis() < 600 {
            std::hint::black_box(t);
        }
        let (s, l) = (sensors.read(), others.read());
        eprintln!("{s:?}\n{l:?}\nnode {:?}, nvml {}", sensors.kernel.as_ref().map(|k| (k.node, k.limits)), sensors.nvidia.is_some());
        assert!(s.clock_mhz.is_none_or(|v| (50.0..6000.0).contains(&v)), "{s:?}");
        assert!(s.temperature.is_none_or(|v| (5.0..125.0).contains(&v)), "{s:?}");
        assert!(s.power.is_none_or(|v| v < 300.0) && s.memory_busy.is_none_or(|v| v <= 100.0), "{s:?}");
        assert!([l.cpu, l.gpu, l.encoder].iter().all(|v| (0.0..=100.0).contains(v)), "{l:?}");
        let me = &others.before[&std::process::id()];
        assert!(others.own.eq_ignore_ascii_case(&me.name) && me.time > 1_000_000, "{} {}", me.name, me.time);
        assert!(others.is_own(std::process::id()) && !others.is_own(4));
        assert!(others.before.len() > 20 && others.before.contains_key(&4));
    }
}
