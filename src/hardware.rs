//! What PC this is: for the page Presets, and for the file that is given to an AI. Nothing here needs admin rights, and
//! nothing that identifies the PC or its user is read, such as serial numbers or names.

use crate::monitors;
use std::os::windows::io::AsRawHandle;
use windows::core::{Interface, HSTRING};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Storage::FileSystem::{BusTypeAta, BusTypeNvme, BusTypeSata, BusTypeUsb, GetDiskFreeSpaceExW, GetLogicalDrives, FILE_SHARE_READ, FILE_SHARE_WRITE, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, STORAGE_BUS_TYPE};
use windows::Win32::System::Ioctl::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemInformation::*;
use windows::Win32::System::Threading::{GetActiveProcessorCount, ALL_PROCESSOR_GROUPS};
use windows::Win32::System::IO::DeviceIoControl;

const GB: f64 = 1073741824.0;

/// What it is, and one or more of it, in words.
pub type Parts = Vec<(&'static str, Vec<String>)>;

/// Takes a moment.
pub fn scan() -> Parts {
    let screens = monitors::all();
    let screens = screens.iter().map(|m| format!("{}x{} at {} Hz{}", m.size.0, m.size.1, m.hz, if m.main && screens.len() > 1 { " (main)" } else { "" }));
    let mut parts = vec![
        ("Graphics card", graphics()),
        ("Processor", vec![processor()]),
        ("Memory", vec![memory()]),
        ("Drives", drives()),
        ("Monitors", screens.collect()),
        ("Windows", windows_version()),
    ];
    parts.retain(|p| p.1.iter().any(|v| !v.is_empty()));
    parts
}

// ---- registry ---------------------------------------------------------------------------------------------

fn string(root: HKEY, key: &str, name: &str) -> Option<String> {
    let mut text = [0u16; 256];
    let mut size = std::mem::size_of_val(&text) as u32;
    let done = unsafe { RegGetValueW(root, &HSTRING::from(key), &HSTRING::from(name), RRF_RT_REG_SZ, None, Some(text.as_mut_ptr() as _), Some(&mut size)) };
    done.is_ok().then(|| monitors::text(&text).trim().to_string()).filter(|t| !t.is_empty())
}

fn number(root: HKEY, key: &str, name: &str) -> Option<u32> {
    let (mut v, mut size) = (0u32, 4);
    let done = unsafe { RegGetValueW(root, &HSTRING::from(key), &HSTRING::from(name), RRF_RT_REG_DWORD, None, Some(&mut v as *mut u32 as _), Some(&mut size)) };
    done.is_ok().then_some(v)
}

fn windows_version() -> Vec<String> {
    const KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let get = |name| string(HKEY_LOCAL_MACHINE, KEY, name).unwrap_or_default();
    let build = get("CurrentBuild");
    // (Windows 11 still calls itself 10 there.)
    let mut product = get("ProductName");
    if build.parse().is_ok_and(|b: u32| b >= 22000) {
        product = product.replace("Windows 10", "Windows 11");
    }
    let mut all = vec![format!("{product} {}, build {build}.{}", get("DisplayVersion"), number(HKEY_LOCAL_MACHINE, KEY, "UBR").unwrap_or(0))];
    if let Some(v) = number(HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Control\GraphicsDrivers", "HwSchMode") {
        all.push(format!("Hardware-accelerated GPU scheduling: {}", if v == 2 { "on" } else { "off" }));
    }
    // (It is on unless it was switched off.)
    let game_mode = number(HKEY_CURRENT_USER, r"Software\Microsoft\GameBar", "AutoGameModeEnabled").unwrap_or(1);
    all.push(format!("Game Mode: {}", if game_mode != 0 { "on" } else { "off" }));
    all
}

// ---- graphics card and processor --------------------------------------------------------------------------

fn graphics() -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else { return all };
        for i in 0.. {
            let Ok(a) = factory.EnumAdapters1(i) else { break };
            let Ok(d) = a.GetDesc1() else { continue };
            if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            let driver = a.CheckInterfaceSupport(&IDXGIDevice::IID).map(|v| driver(d.VendorId, v as u64)).unwrap_or_default();
            let text = format!("{}, {:.0} GB video memory{driver}", monitors::text(&d.Description).trim(), d.DedicatedVideoMemory as f64 / GB);
            if !all.contains(&text) {
                all.push(text);
            }
        }
    }
    all
}

fn driver(vendor: u32, v: u64) -> String {
    let p = [v >> 48, v >> 32 & 0xFFFF, v >> 16 & 0xFFFF, v & 0xFFFF];
    if vendor == 0x10DE {
        // What NVIDIA calls 566.36 is 32.0.15.6636 for Windows.
        let n = (p[2] % 10) * 10000 + p[3];
        format!(", driver {}.{:02}", n / 100, n % 100)
    } else {
        format!(", driver {}.{}.{}.{}", p[0], p[1], p[2], p[3])
    }
}

fn processor() -> String {
    let name = string(HKEY_LOCAL_MACHINE, r"HARDWARE\DESCRIPTION\System\CentralProcessor\0", "ProcessorNameString").unwrap_or_default();
    let threads = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) };
    let cores = cores();
    format!("{name}, {cores} cores, {threads} threads")
}

fn cores() -> usize {
    unsafe {
        let mut size = 0;
        let _ = GetLogicalProcessorInformationEx(RelationProcessorCore, None, &mut size);
        let mut data = vec![0u64; size as usize / 8 + 1];
        if GetLogicalProcessorInformationEx(RelationProcessorCore, Some(data.as_mut_ptr() as _), &mut size).is_err() {
            return 0;
        }
        // One entry for each core. They differ in size, which is the second number of each.
        let bytes = std::slice::from_raw_parts(data.as_ptr() as *const u8, size as usize);
        let (mut at, mut n) = (0, 0);
        while let Some(s) = bytes.get(at + 4..at + 8) {
            at += u32::from_le_bytes([s[0], s[1], s[2], s[3]]).max(8) as usize;
            n += 1;
        }
        n
    }
}

// ---- memory -----------------------------------------------------------------------------------------------

fn memory() -> String {
    unsafe {
        let size = GetSystemFirmwareTable(RSMB, 0, None);
        let mut table = vec![0u8; size as usize];
        GetSystemFirmwareTable(RSMB, 0, Some(&mut table));
        // (A header of 8 bytes comes first.)
        if let Some(text) = table.get(8..).and_then(modules) {
            return text;
        }
    }
    format!("{:.0} GB", memory_mb() as f64 / 1024.0)
}

/// What Windows can use.
pub fn memory_mb() -> u64 {
    let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    let _ = unsafe { GlobalMemoryStatusEx(&mut m) };
    m.ullTotalPhys >> 20
}

/// Whether Windows asks before something gets admin rights (UAC). Some people switch that off.
pub fn asks_for_permission() -> bool {
    const KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System";
    ["EnableLUA", "ConsentPromptBehaviorAdmin"].iter().all(|v| number(HKEY_LOCAL_MACHINE, KEY, v) != Some(0))
}

/// From the tables of the BIOS (SMBIOS): "32 GB DDR5 at 6000 MT/s, 2 modules".
fn modules(mut t: &[u8]) -> Option<String> {
    let (mut megabytes, mut count, mut kind, mut speed) = (0u64, 0, "", 0);
    while t.len() >= 4 {
        let (what, length) = (t[0], t[1] as usize);
        if length < 4 || length > t.len() {
            break;
        }
        let word = |at: usize| if at + 2 <= length { u16::from_le_bytes([t[at], t[at + 1]]) } else { 0 };
        if what == 17 {
            let size = match word(12) {
                0 | 0xFFFF => 0,
                0x7FFF if length >= 32 => u32::from_le_bytes([t[28], t[29], t[30], t[31]]) as u64 & 0x7FFF_FFFF,
                s if s & 0x8000 != 0 => (s & 0x7FFF) as u64 / 1024,
                s => s as u64,
            };
            // (Chips of the BIOS itself are in there too.)
            let name = match t.get(18) {
                Some(0x18) => "DDR3",
                Some(0x1A) => "DDR4",
                Some(0x1B) => "LPDDR",
                Some(0x1C) => "LPDDR2",
                Some(0x1D) => "LPDDR3",
                Some(0x1E) => "LPDDR4",
                Some(0x22) => "DDR5",
                Some(0x23) => "LPDDR5",
                _ => "",
            };
            if size > 0 && !(size < 512 && name.is_empty()) {
                (megabytes, count, kind) = (megabytes + size, count + 1, name);
                speed = [word(32), word(21)].into_iter().find(|s| *s != 0 && *s != 0xFFFF).unwrap_or(0);
            }
        }
        // Strings follow, up to two zeros.
        let end = t[length..].windows(2).position(|w| w == [0, 0])?;
        t = &t[length + end + 2..];
    }
    let speed = if speed > 0 { format!(" at {speed} MT/s") } else { String::new() };
    let kind = if kind.is_empty() { String::new() } else { format!(" {kind}") };
    (megabytes > 0).then(|| format!("{} GB{kind}{speed}, {count} module{}", megabytes / 1024, if count == 1 { "" } else { "s" }))
}

// ---- drives -----------------------------------------------------------------------------------------------

/// To ask something about it; reading it would need admin rights.
fn device(name: &str) -> Option<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().access_mode(0).share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0).open(format!(r"\\.\{name}")).ok()
}

/// The answer, in whole u64 so that every structure may begin there.
fn ask(d: &std::fs::File, code: u32, question: Option<STORAGE_PROPERTY_ID>) -> Option<Vec<u64>> {
    let mut answer = vec![0u64; 256];
    let question = question.map(|id| STORAGE_PROPERTY_QUERY { PropertyId: id, QueryType: PropertyStandardQuery, ..Default::default() });
    let (at, size) = question.as_ref().map_or((None, 0), |q| (Some(q as *const _ as _), std::mem::size_of::<STORAGE_PROPERTY_QUERY>() as u32));
    let mut n = 0;
    unsafe { DeviceIoControl(HANDLE(d.as_raw_handle() as _), code, at, size, Some(answer.as_mut_ptr() as _), 2048, Some(&mut n), None) }.ok()?;
    Some(answer)
}

#[allow(non_upper_case_globals)] // Windows' own names
fn kind(bus: STORAGE_BUS_TYPE, seeks: Option<bool>) -> &'static str {
    match (bus, seeks) {
        (BusTypeNvme, _) => "NVMe SSD",
        (BusTypeUsb, Some(false)) => "USB SSD or stick",
        (BusTypeUsb, _) => "USB drive",
        (_, Some(true)) => "HDD",
        (BusTypeSata | BusTypeAta, Some(false)) => "SATA SSD",
        (_, Some(false)) => "SSD",
        _ => "drive of unknown kind",
    }
}

fn drives() -> Vec<String> {
    // Which drive each letter is on. (One that spans several counts for the first.)
    let mask = unsafe { GetLogicalDrives() };
    let letters: Vec<(char, u32)> = ('A'..='Z')
        .enumerate()
        .filter(|(i, _)| mask >> i & 1 == 1)
        .filter_map(|(_, l)| {
            let answer = ask(&device(&format!("{l}:"))?, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, None)?;
            let e = unsafe { &*(answer.as_ptr() as *const VOLUME_DISK_EXTENTS) };
            (e.NumberOfDiskExtents > 0).then_some((l, e.Extents[0].DiskNumber))
        })
        .collect();
    let mut all = Vec::new();
    for number in 0..32 {
        let Some(d) = device(&format!("PhysicalDrive{number}")) else { continue };
        let Some(about) = ask(&d, IOCTL_STORAGE_QUERY_PROPERTY, Some(StorageDeviceProperty)) else { continue };
        let seeks = ask(&d, IOCTL_STORAGE_QUERY_PROPERTY, Some(StorageDeviceSeekPenaltyProperty)).map(|a| a[1] as u8 != 0);
        let size = ask(&d, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, None).map_or(0, |a| unsafe { (*(a.as_ptr() as *const DISK_GEOMETRY_EX)).DiskSize });
        let (bus, name) = unsafe {
            let s = &*(about.as_ptr() as *const STORAGE_DEVICE_DESCRIPTOR);
            let bytes = std::slice::from_raw_parts(about.as_ptr() as *const u8, about.len() * 8);
            let name = bytes.get(s.ProductIdOffset as usize..).filter(|_| s.ProductIdOffset > 0).unwrap_or_default();
            (s.BusType, String::from_utf8_lossy(name.split(|b| *b == 0).next().unwrap_or_default()).trim().to_string())
        };
        let on: Vec<String> = letters
            .iter()
            .filter(|l| l.1 == number)
            .map(|(l, _)| {
                let mut free = 0;
                let _ = unsafe { GetDiskFreeSpaceExW(&HSTRING::from(format!("{l}:\\")), Some(&mut free), None, None) };
                format!("{l}: with {:.0} GB free", free as f64 / 1e9)
            })
            .collect();
        let on = if on.is_empty() { String::new() } else { format!(" ({})", on.join(", ")) };
        all.push(format!("{}: {name}, {:.0} GB{on}", kind(bus, seeks), size as f64 / 1e9));
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_from_the_bios_tables() {
        let module = |megabytes: u16, kind: u8, speed: u16| {
            let mut m = vec![0u8; 34];
            (m[0], m[1], m[18]) = (17, 34, kind);
            m[12..14].copy_from_slice(&megabytes.to_le_bytes());
            m[32..34].copy_from_slice(&speed.to_le_bytes());
            m.extend(b"DIMM\0\0");
            m
        };
        let other = [1u8, 5, 0, 0, 9, b'x', 0, 0];
        let t = [other.to_vec(), module(16384, 0x22, 6000), module(0, 2, 0), module(16384, 0x22, 6000), vec![127, 4, 0, 0, 0, 0]].concat();
        assert_eq!(modules(&t).unwrap(), "32 GB DDR5 at 6000 MT/s, 2 modules");
        assert_eq!((modules(&[]), modules(&[17, 200, 0, 0]), modules(&other)), (None, None, None));
    }

    #[test]
    fn names_of_drives_and_drivers() {
        assert_eq!((kind(BusTypeNvme, None), kind(BusTypeSata, Some(true)), kind(BusTypeSata, Some(false))), ("NVMe SSD", "HDD", "SATA SSD"));
        assert_eq!(driver(0x10DE, 32 << 48 | 15 << 16 | 6636), ", driver 566.36");
        assert_eq!(driver(0x1002, 32 << 48 | 21025 << 16 | 1024), ", driver 32.0.21025.1024");
    }

    #[test]
    fn this_pc_has_everything() {
        let parts = scan();
        println!("{parts:#?}");
        for what in ["Processor", "Memory", "Windows"] {
            assert!(parts.iter().any(|p| p.0 == what), "{what}");
        }
    }
}
