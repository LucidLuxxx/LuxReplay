//! Automatic updates, if the user wants them: when LuxReplay starts, it asks GitHub for its latest release, downloads it
//! if it is newer, and installs it.
//!
//! No program can replace itself while it runs. So a copy of this one (`ARG`) ends it, runs the installer or unpacks the
//! portable version, and starts the program again, whether that worked or not.

use crate::{config, runtime, tools, tray};
use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};

/// Internal argument.
pub const ARG: &str = "--update";

const LATEST: &str = "https://api.github.com/repos/LucidLuxxx/LuxReplay/releases/latest";
const FILES: &str = "https://github.com/LucidLuxxx/LuxReplay/releases/download/";
const OWN: &str = env!("CARGO_PKG_VERSION");
/// The version that is being installed.
const TRIED: &str = "tried.txt";
/// One that couldn't be: it isn't tried again and again.
const FAILED: &str = "failed.txt";

pub struct Update {
    version: String,
    file: PathBuf,
}

#[derive(Debug, PartialEq)]
struct Release {
    version: String,
    url: String,
    sha256: String,
}

fn dir() -> PathBuf {
    config::dir().join("update")
}

/// The installer leaves its uninstaller next to the program.
fn installed() -> bool {
    runtime::folder().join("unins000.exe").is_file()
}

fn numbers(version: &str) -> Option<[u32; 3]> {
    let all: Vec<u32> = version.split('.').map(|n| n.parse().ok()).collect::<Option<_>>()?;
    all.try_into().ok()
}

/// What to download, if the release is newer than `own`.
fn newer(release: &Value, own: &str, installed: bool) -> Option<Release> {
    let version = release["tag_name"].as_str()?.trim_start_matches('v');
    if numbers(version)? <= numbers(own)? {
        return None;
    }
    let name = if installed { format!("LuxReplay-Setup-{version}.exe") } else { format!("LuxReplay-Portable-{version}.zip") };
    let asset = release["assets"].as_array()?.iter().find(|a| a["name"] == name.as_str())?;
    let url = asset["browser_download_url"].as_str().filter(|u| u.starts_with(FILES))?;
    let sha256 = asset["digest"].as_str()?.strip_prefix("sha256:")?;
    Some(Release { version: version.into(), url: url.into(), sha256: sha256.into() })
}

/// Downloads a newer version, if there is one. Takes a while, and says nothing if it fails: the next start tries again.
pub fn find() -> Option<Update> {
    let dir = dir();
    std::fs::create_dir_all(&dir).ok()?;
    // Right after Windows has started there may be no connection yet.
    let answer = (0..4).find_map(|i| {
        if i > 0 {
            std::thread::sleep(Duration::from_secs(15));
        }
        let to = dir.join("latest.json");
        tools::download(LATEST, &to).ok()?;
        let text = std::fs::read(&to).ok();
        let _ = std::fs::remove_file(to);
        text
    })?;
    let Release { version, url, sha256 } = newer(&serde_json::from_slice(&answer).ok()?, OWN, installed())?;
    if std::fs::read_to_string(dir.join(FAILED)).is_ok_and(|v| v == version) {
        return None;
    }
    let file = dir.join(if installed() { "setup.exe" } else { "portable.zip" });
    let right = || std::fs::read(&file).is_ok_and(|f| tools::sha256(&f).eq_ignore_ascii_case(&sha256));
    // (It may be there from the last time.)
    if !right() {
        tools::download(&url, &file).ok()?;
        if !right() {
            let _ = std::fs::remove_file(&file);
            return None;
        }
    }
    Some(Update { version, file })
}

impl Update {
    /// This program is ended soon after.
    pub fn install(&self) -> std::io::Result<()> {
        let helper = dir().join("LuxReplay-Update.exe");
        let exe = std::env::current_exe()?;
        std::fs::copy(&exe, &helper)?;
        std::fs::write(dir().join(TRIED), &self.version)?;
        Command::new(helper).arg(ARG).arg(std::process::id().to_string()).arg(exe).arg(&self.file).current_dir(dir()).spawn().map(|_| ())
    }
}

/// The copy: the process to end, its exe, and what to install.
pub fn run() {
    let args: Vec<_> = std::env::args_os().skip(2).collect();
    let [process, exe, file] = &args[..] else { return };
    let (exe, file) = (Path::new(exe), Path::new(file));
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, false, process.to_string_lossy().parse().unwrap_or(0));
        if let Some(t) = tray::running() {
            tray::order(t, tray::EXIT);
        }
        if let Ok(p) = process {
            WaitForSingleObject(p, 15000);
            let _ = CloseHandle(p);
        }
    }
    let folder = exe.parent().unwrap_or(Path::new("."));
    if file.extension().is_some_and(|e| e == "zip") {
        let _ = unpack(file, exe);
    } else {
        let _ = Command::new(file).args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"]).arg(format!("/DIR={}", folder.display())).status();
    }
    // (If nothing was installed, the old one notices.)
    let _ = Command::new(exe).current_dir(folder).spawn();
}

/// The files of the portable version over those next to `exe`.
fn unpack(zip: &Path, exe: &Path) -> Result<(), String> {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(zip).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let mut read = |name: &str| {
        let mut content = Vec::new();
        archive.by_name(name).map_err(|e| e.to_string())?.read_to_end(&mut content).map_err(|e| e.to_string())?;
        Ok::<_, String>(content)
    };
    let new = read("LuxReplay.exe")?;
    // A program that still runs can be renamed, but not overwritten.
    let old = exe.with_extension("old");
    let _ = std::fs::remove_file(&old);
    std::fs::rename(exe, &old).map_err(|e| e.to_string())?;
    if let Err(e) = std::fs::write(exe, new) {
        let _ = std::fs::remove_file(exe);
        let _ = std::fs::rename(&old, exe);
        return Err(e.to_string());
    }
    let _ = std::fs::remove_file(old);
    // (Someone may be reading it. The program matters more.)
    if let Ok(manual) = read("LuxReplay-Manual.pdf") {
        let _ = std::fs::write(exe.with_file_name("LuxReplay-Manual.pdf"), manual);
    }
    Ok(())
}

/// Whether the last update has worked, once after it was tried: a title and a text for the user.
pub fn outcome() -> Option<(String, String)> {
    let dir = dir();
    let version = std::fs::read_to_string(dir.join(TRIED)).ok()?;
    if version == OWN {
        // (Its helper may not have ended yet.)
        let _ = std::fs::remove_file(dir.join(TRIED));
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(3));
            std::fs::remove_dir_all(dir)
        });
        Some((format!("LuxReplay was updated to {OWN}"), "It is running and ready to save your replays.".into()))
    } else {
        let _ = std::fs::rename(dir.join(TRIED), dir.join(FAILED));
        Some((format!("LuxReplay {version} could not be installed"), format!("Version {OWN} goes on. You can download the new one from github.com/LucidLuxxx/LuxReplay.")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn release(tag: &str, url: &str) -> Value {
        let asset = |name: &str| json!({ "name": name, "browser_download_url": format!("{url}{name}"), "digest": "sha256:ab" });
        json!({ "tag_name": tag, "assets": [asset("LuxReplay-Portable-2.10.0.zip"), asset("LuxReplay-Setup-2.10.0.exe")] })
    }

    #[test]
    fn only_a_newer_version_is_installed() {
        let r = release("v2.10.0", FILES);
        assert!(newer(&r, "2.9.3", true).unwrap().url.ends_with("LuxReplay-Setup-2.10.0.exe"));
        assert!(newer(&r, "2.9.3", false).unwrap().url.ends_with("LuxReplay-Portable-2.10.0.zip"));
        assert_eq!([newer(&r, "2.10.0", true), newer(&r, "2.10.1", true), newer(&r, "3.0.0", true)], [None, None, None]);
    }

    /// What GitHub really answers, and both files.
    #[test]
    #[ignore]
    fn live_latest_release() {
        let dir = std::env::temp_dir().join("LuxReplay update test");
        std::fs::create_dir_all(&dir).unwrap();
        let to = dir.join("file");
        tools::download(LATEST, &to).unwrap();
        let answer: Value = serde_json::from_slice(&std::fs::read(&to).unwrap()).unwrap();
        for installed in [true, false] {
            let r = newer(&answer, "0.0.1", installed).unwrap();
            tools::download(&r.url, &to).unwrap();
            assert_eq!(tools::sha256(&std::fs::read(&to).unwrap()), r.sha256);
            println!("{}", r.url);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn nothing_from_somewhere_else() {
        assert_eq!(newer(&release("v2.10.0", "https://example.com/"), "2.9.3", true), None);
        assert_eq!(newer(&release("nightly", FILES), "2.9.3", true), None);
        assert_eq!(newer(&json!({ "message": "API rate limit exceeded" }), "2.9.3", true), None);
    }
}
