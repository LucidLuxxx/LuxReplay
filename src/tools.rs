//! What the overlay measures with: PresentMon and LibreHardwareMonitor. Like OBS they aren't part of this program, but
//! are downloaded from their official releases when the overlay is used for the first time.

use sha2::{Digest, Sha256};
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};

const PRESENTMON: (&str, &str) = (
    "https://github.com/GameTechDev/PresentMon/releases/download/v2.6.1/PresentMon-2.6.1-x64.exe",
    "809c339627136cb618b1c702a330045614d90bed42a9a4c74f0d817d8142845a",
);
const LIBREHARDWAREMONITOR: (&str, &str) = (
    "https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/releases/download/v0.9.6/LibreHardwareMonitor.zip",
    "086d9f1b5a99e643edc2cfaaac16051685b551e4c5ac0b32a57c58c0e529c001",
);
/// Changes whenever one of them does.
const VERSION: &str = "PresentMon 2.6.1, LibreHardwareMonitor 0.9.6";
const COMPLETE: &str = "versions.txt";

/// Parts of LibreHardwareMonitor's own window.
const WINDOW_PARTS: [&str; 4] = ["Aga.Controls.dll", "OxyPlot.dll", "OxyPlot.WindowsForms.dll", "Microsoft.Win32.TaskScheduler.dll"];

const SENSORS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/LuxReplaySensors.exe"));

fn folder() -> PathBuf {
    crate::runtime::folder().join("overlay-tools")
}

pub fn ready() -> bool {
    std::fs::read_to_string(folder().join(COMPLETE)).is_ok_and(|v| v == VERSION)
}

/// The helper in sensors/, unpacked if this isn't the same version.
pub fn sensors() -> Result<PathBuf, String> {
    let exe = folder().join("LuxReplaySensors.exe");
    if std::fs::read(&exe).map_or(true, |now| now != SENSORS) {
        std::fs::write(&exe, SENSORS).map_err(|e| format!("The overlay's helper could not be unpacked: {e}"))?;
    }
    Ok(exe)
}

/// About 8 MB.
pub fn install() -> Result<(), String> {
    let dir = folder();
    let _ = std::fs::remove_file(dir.join(COMPLETE));
    std::fs::create_dir_all(&dir).map_err(|e| format!("The overlay's tools can't be saved: {e}"))?;
    std::fs::write(dir.join("PresentMon.exe"), fetch(PRESENTMON, &dir)?).map_err(|e| e.to_string())?;
    let zip = fetch(LIBREHARDWAREMONITOR, &dir)?;
    unpack(&zip, &dir)?;
    std::fs::write(dir.join(COMPLETE), VERSION).map_err(|e| e.to_string())
}

/// With the curl that is part of Windows.
pub fn download(url: &str, to: &Path) -> Result<(), String> {
    let windows = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    let done = std::process::Command::new(format!("{windows}\\System32\\curl.exe"))
        .args(["--silent", "--show-error", "--fail", "--location", "--proto", "=https", "--proto-redir", "=https", "--max-time", "300", "--output"])
        .arg(to)
        .arg(url)
        .creation_flags(0x0800_0000) // no console window
        .output()
        .map_err(|e| format!("The download could not be started: {e}"))?;
    if !done.status.success() {
        return Err(format!("The download failed. {}", String::from_utf8_lossy(&done.stderr).trim()));
    }
    Ok(())
}

pub fn sha256(content: &[u8]) -> String {
    Sha256::digest(content).iter().map(|b| format!("{b:02x}")).collect()
}

/// Nothing with another checksum gets any further.
fn fetch((url, expected): (&str, &str), dir: &Path) -> Result<Vec<u8>, String> {
    let part = dir.join("download.tmp");
    let done = download(url, &part);
    let content = std::fs::read(&part).unwrap_or_default();
    let _ = std::fs::remove_file(part);
    done?;
    if sha256(&content) != expected {
        return Err(format!("{url} isn't the file that was expected, so it was thrown away."));
    }
    Ok(content)
}

/// The library and what it needs: the DLLs at the top of the archive.
fn unpack(zip: &[u8], dir: &Path) -> Result<(), String> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zip)).map_err(|e| e.to_string())?;
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
        let name = file.name().to_string();
        if name.ends_with(".dll") && !name.contains(['/', '\\', ':']) && !WINDOW_PARTS.contains(&name.as_str()) {
            let mut content = Vec::new();
            file.read_to_end(&mut content).map_err(|e| e.to_string())?;
            std::fs::write(dir.join(&name), content).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}
