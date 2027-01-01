//! The OBS runtime: libobs and the plugins for capturing and encoding.
//!
//! It isn't part of this program. On the first start the official OBS Studio release is downloaded from GitHub, its
//! SHA-256 is checked, and what a replay buffer needs of it is put next to the exe. It has to be there: libobs looks for
//! its helper programs in the folder of the running exe.

use libobs_bootstrapper::{ObsBootstrapper, ObsBootstrapperOptions};
use std::path::{Path, PathBuf};

pub const OBS_VERSION: &str = libobs_bootstrapper::DEFAULT_OBS_VERSION;

/// The plugins that are kept. Everything else would only cost memory and disk space.
const PLUGINS: [&str; 7] = ["coreaudio-encoder", "obs-ffmpeg", "obs-nvenc", "obs-qsv11", "obs-x264", "win-capture", "win-wasapi"];

/// Parts of the OBS window that the release contains besides.
const LEFTOVERS: [&str; 6] = ["datachannel.dll", "iconengines", "libobs-opengl.dll", "lua51.dll", "platforms", "styles"];

/// Written last, so that a download that was cut short isn't taken for a complete one.
const COMPLETE: &str = "obs-runtime.txt";

pub fn folder() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_else(|| ".".into())
}

fn cache() -> PathBuf {
    folder().join("obs-download")
}

pub fn ready() -> bool {
    std::fs::read_to_string(folder().join(COMPLETE)).is_ok_and(|v| v.trim() == OBS_VERSION) && folder().join("obs.dll").is_file()
}

/// Bytes on disk so far; the download itself doesn't say how far it is.
pub fn downloaded() -> u64 {
    fn size(dir: &Path) -> u64 {
        std::fs::read_dir(dir).map_or(0, |d| d.flatten().map(|e| e.metadata().map_or(0, |m| if m.is_dir() { size(&e.path()) } else { m.len() })).sum())
    }
    size(&cache())
}

/// Takes a minute or so, depending on the connection.
pub fn install() -> Result<(), String> {
    let dir = folder();
    let probe = dir.join("obs-download.tmp");
    std::fs::write(&probe, "").map_err(|_| format!("LuxReplay can't write to its own folder ({}). Move it somewhere else, for example into your user folder.", dir.display()))?;
    let _ = std::fs::remove_file(probe);
    let _ = std::fs::remove_file(dir.join(COMPLETE));
    let options = ObsBootstrapperOptions::new().set_install_dir(&dir).set_cache_dir(cache());
    let rt = tokio::runtime::Builder::new_current_thread().build().map_err(|e| e.to_string())?;
    let done = rt.block_on(ObsBootstrapper::bootstrap(&options)).map_err(|e| e.to_string());
    let _ = std::fs::remove_dir_all(cache());
    done?;
    prune(&dir);
    std::fs::write(dir.join(COMPLETE), OBS_VERSION).map_err(|e| e.to_string())
}

fn remove(path: PathBuf) {
    let _ = if path.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
}

fn prune(dir: &Path) {
    LEFTOVERS.iter().for_each(|f| remove(dir.join(f)));
    for sub in ["obs-plugins/64bit", "data/obs-plugins"] {
        for entry in std::fs::read_dir(dir.join(sub)).into_iter().flatten().flatten() {
            let (name, path) = (entry.file_name().to_string_lossy().to_lowercase(), entry.path());
            let plugin = name.split('.').next().unwrap_or_default();
            if !PLUGINS.contains(&plugin) {
                remove(path);
            }
        }
    }
}
