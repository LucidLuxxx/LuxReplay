//! The replay buffer itself: OBS's own, fed by OBS's monitor and sound capture.

use crate::config::{self, Color, Config, Values};
use crate::monitors;
use libobs_wrapper::capabilities::EncoderKind;
use libobs_wrapper::context::ObsContext;
use libobs_wrapper::data::audio::{AudioMixIndex, AudioMixMask, AudioEncoderSlot, LinearVolume, ObsAudioInfo};
use libobs_wrapper::data::output::{ObsOutputTrait, ObsReplayBufferOutputRef};
use libobs_wrapper::data::video::{ObsVideoInfo, ObsVideoInfoBuilder};
use libobs_wrapper::data::ObsData;
use libobs_wrapper::enums::{ObsColorspace, ObsSamplesPerSecond, ObsScaleType, ObsSpeakerLayout, ObsVideoFormat, ObsVideoRange};
use libobs_wrapper::logger::FileLogger;
use libobs_wrapper::scenes::ObsSceneRef;
use libobs_wrapper::sources::{ObsSourceAudioExt, ObsSourceRef};
use libobs_wrapper::utils::{ObsError, ObsPath, OutputInfo, StartupInfo};
use libobs_wrapper::sys;
use serde_json::{json, Value};
use std::path::PathBuf;

/// The first of these that this PC has is used until the user picks one.
const PREFERRED: [&str; 5] = ["obs_nvenc_h264_tex", "h264_texture_amf", "obs_qsv11_v2", "obs_x264", "ffmpeg_aom_av1"];

#[derive(Clone, Copy, Default)]
struct Counted {
    total: u32,
    /// The graphics card was too busy to draw them.
    lagged: u32,
    /// The encoder was.
    skipped: u32,
}

pub struct Recorder {
    output: ObsReplayBufferOutputRef,
    /// What is recorded, in a few words.
    pub summary: String,
    /// The encoder and its settings, line by line.
    pub details: Vec<String>,
    counted: std::cell::Cell<Counted>,
    monitor: monitors::Monitor,
    // libobs needs these for as long as it records.
    _scene: ObsSceneRef,
    _context: ObsContext,
}

/// The same for recording and for the window that lists the encoders' settings.
pub fn start_obs(video: ObsVideoInfo, log: &str) -> Result<ObsContext, String> {
    let dir = config::dir();
    let _ = std::fs::create_dir_all(&dir);
    let logger = FileLogger::from_file(&dir.join(log)).map_err(words)?;
    let audio = ObsAudioInfo::new(ObsSamplesPerSecond::F48000, ObsSpeakerLayout::Stereo, 960, false);
    StartupInfo::new()
        .set_video_info(video)
        .set_audio_info(audio)
        .set_module_config_path(ObsPath::new(&dir.join("obs").display().to_string()))
        .set_logger(Box::new(logger))
        .start()
        .map_err(words)
}

pub fn words(e: ObsError) -> String {
    e.to_string()
}

/// Encoders that can be chosen, as libobs' name, readable name and codec.
pub fn encoders(obs: &ObsContext, kind: EncoderKind) -> Result<Vec<(String, String, String)>, String> {
    let all = obs.encoder_types().map_err(words)?;
    Ok(all
        .iter()
        .filter(|e| e.kind() == kind && !e.is_deprecated() && !e.is_internal())
        .map(|e| (e.id().into(), e.display_name().unwrap_or(e.id()).into(), e.codec().unwrap_or_default().into()))
        .collect())
}

pub fn best(available: &[(String, String, String)]) -> Option<&str> {
    let has = |id: &str| available.iter().find(|e| e.0 == id);
    PREFERRED.iter().find_map(|id| has(id)).or(available.first()).map(|e| e.0.as_str())
}

pub fn data(obs: &ObsContext, v: Values) -> Result<ObsData, String> {
    ObsData::from_json(&Value::Object(v).to_string(), obs.runtime().clone()).map_err(words)
}

/// Encoders want even numbers, and the width follows from the height.
fn scaled((w, h): (u32, u32), height: u32) -> (u32, u32) {
    let height = if height == 0 { h } else { height.min(h) };
    ((((w as u64 * height as u64 + h as u64 / 2) / h as u64) as u32) & !1, height & !1)
}

fn video(cfg: &Config, size: (u32, u32)) -> ObsVideoInfo {
    let (w, h) = scaled(size, cfg.height);
    let (format, space) = match cfg.color {
        Color::Nv12 => (ObsVideoFormat::NV12, ObsColorspace::CS709),
        Color::I444 => (ObsVideoFormat::I444, ObsColorspace::CS709),
        Color::P010 => (ObsVideoFormat::P010, ObsColorspace::CS709),
        Color::Hdr => (ObsVideoFormat::P010, ObsColorspace::CS2100PQ),
    };
    ObsVideoInfoBuilder::new()
        .base_width(size.0)
        .base_height(size.1)
        .output_width(w)
        .output_height(h)
        .fps_num(cfg.fps)
        .output_format(format)
        .colorspace(space)
        .range(if cfg.full_range { ObsVideoRange::Full } else { ObsVideoRange::Partial })
        .scale_type(ObsScaleType::Bicubic)
        .build()
}

impl Recorder {
    pub fn start(cfg: &mut Config) -> Result<Recorder, String> {
        let monitor = monitors::find(&cfg.monitor).ok_or("No monitor found.")?;
        std::fs::create_dir_all(&cfg.save_dir).map_err(|e| format!("The folder for replays can't be used: {e}"))?;
        let mut obs = start_obs(video(cfg, monitor.size), "recorder.log")?;

        // What is recorded.
        let mut scene = obs.scene("replay", Some(0)).map_err(words)?;
        let source = |id: &str, name: &str, settings: Value| -> Result<ObsSourceRef, String> {
            let settings = data(&obs, settings.as_object().cloned().unwrap_or_default())?;
            let kind = obs.source_type(id).map_err(words)?.ok_or(format!("This OBS has no {id}."))?;
            obs.create_source(&kind, name, Some(settings)).map_err(words)
        };
        let screen = source("monitor_capture", "screen", json!({ "monitor_id": monitor.id, "method": 0, "capture_cursor": cfg.cursor, "force_sdr": cfg.force_sdr }))?;
        scene.add(screen).map_err(words)?;
        let (first, second) = (AudioMixIndex::new(0).map_err(words)?, AudioMixIndex::new(1).map_err(words)?);
        let two_tracks = cfg.desktop_audio && cfg.mic && cfg.mic_own_track;
        if cfg.desktop_audio {
            let s = source("wasapi_output_capture", "desktop", json!({ "device_id": cfg.desktop_device }))?;
            s.set_audio_mixes(AudioMixMask::empty().with_mix(first)).map_err(words)?;
            scene.add(s).map_err(words)?;
        }
        if cfg.mic {
            let s = source("wasapi_input_capture", "microphone", json!({ "device_id": cfg.mic_device }))?;
            s.set_audio_mixes(AudioMixMask::empty().with_mix(if two_tracks { second } else { first })).map_err(words)?;
            s.set_volume(LinearVolume::new(cfg.mic_volume_percent as f32 / 100.0).map_err(words)?).map_err(words)?;
            scene.add(s).map_err(words)?;
        }

        // How it is encoded.
        let available = encoders(&obs, EncoderKind::Video)?;
        if !available.iter().any(|e| e.0 == cfg.video_encoder) {
            if !cfg.video_encoder.is_empty() {
                return Err(format!("The encoder {} isn't available on this PC. Choose another one.", cfg.video_encoder));
            }
            cfg.video_encoder = best(&available).ok_or("OBS found no video encoder.")?.into();
        }
        let id = cfg.video_encoder.clone();
        let keyframe_distance = cfg.settings_of(&id).get("keyint_sec").and_then(Value::as_i64).filter(|s| (1..=20).contains(s)).unwrap_or(2);
        let output_settings = json!({
            "directory": cfg.save_dir.replace('\\', "/"),
            "format": format!("{} %CCYY-%MM-%DD %hh-%mm-%ss", cfg.file_prefix).trim(),
            "extension": cfg.container,
            "allow_spaces": true,
            // OBS drops everything before the last keyframe that still fits, so this is never shorter than asked for.
            "max_time_sec": cfg.replay_seconds as i64 + keyframe_distance,
            "max_size_mb": cfg.max_memory_mb,
        });
        let output = obs
            .replay_buffer(OutputInfo::new("replay_buffer", "replay", Some(data(&obs, output_settings.as_object().cloned().unwrap_or_default())?), None))
            .map_err(words)?;
        let kind = |id: &str| obs.encoder_type(id).map_err(words)?.ok_or(format!("The encoder {id} isn't available on this PC. Choose another one."));
        let (v, a) = (kind(&cfg.video_encoder)?, kind(&cfg.audio_encoder)?);
        let settings = data(&obs, cfg.settings_of(v.id()).clone())?;
        output.set_video_encoder(obs.create_video_encoder(&v, "video", Some(settings)).map_err(words)?).map_err(words)?;
        for (slot, mix) in [first, second].into_iter().enumerate().take(if two_tracks { 2 } else { 1 }) {
            let settings = data(&obs, cfg.settings_of(a.id()).clone())?;
            let encoder = obs.create_audio_encoder_for_mix(&a, format!("audio {}", slot + 1), Some(settings), mix).map_err(words)?;
            output.set_audio_encoder_at_slot(encoder, AudioEncoderSlot::new(slot).map_err(words)?).map_err(words)?;
        }
        output.start().map_err(|e| format!("{} could not start with these settings. {}", v.display_name().unwrap_or(v.id()), words(e)))?;
        let (w, h) = scaled(monitor.size, cfg.height);
        let summary = format!("{}, {w}x{h} at {} fps", v.display_name().unwrap_or(v.id()), cfg.fps);
        let mut details = vec![v.display_name().unwrap_or(v.id()).to_string()];
        let values = cfg.settings_of(v.id()).clone();
        details.extend(crate::options::form(&obs, v.id(), values).map(|f| crate::options::in_short(&f)).unwrap_or_default());
        details.push(format!("{w}x{h} at {} fps", cfg.fps));
        Ok(Recorder { output, summary, details, counted: Default::default(), monitor, _scene: scene, _context: obs })
    }

    /// Waits until the file is complete.
    pub fn save(&self) -> Result<PathBuf, String> {
        self.output.save_buffer().map(|p| p.to_path_buf()).map_err(words)
    }

    /// Its resolution isn't what it was at the start. (One that is off counts as unchanged.)
    pub fn monitor_changed(&self) -> bool {
        monitors::all().iter().any(|m| m.id == self.monitor.id && m.size != self.monitor.size)
    }

    /// Since the last call: frames, and how many of them are missing in the replay.
    pub fn frames(&self) -> Option<(u32, u32)> {
        let now = self._context.runtime().run_with_obs_result(|| unsafe {
            let video = sys::obs_get_video();
            Counted {
                total: sys::obs_get_total_frames(),
                lagged: sys::obs_get_lagged_frames(),
                skipped: if video.is_null() { 0 } else { sys::video_output_get_skipped_frames(video) },
            }
        });
        let (now, before) = (now.ok()?, self.counted.get());
        self.counted.set(now);
        let lost = now.lagged.wrapping_sub(before.lagged) + now.skipped.wrapping_sub(before.skipped);
        Some((now.total.wrapping_sub(before.total), lost))
    }

    pub fn running(&self) -> bool {
        self.output.is_active().unwrap_or(false)
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let _ = self.output.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_even_and_never_larger_than_the_monitor() {
        assert_eq!(scaled((1920, 1080), 0), (1920, 1080));
        assert_eq!(scaled((1920, 1080), 720), (1280, 720));
        assert_eq!(scaled((1920, 1080), 480), (852, 480));
        assert_eq!(scaled((3440, 1440), 1080), (2580, 1080));
        assert_eq!(scaled((1366, 768), 2160), (1366, 768));
    }

    #[test]
    fn hardware_comes_first() {
        let e = |id: &str| (id.to_string(), id.to_string(), String::new());
        assert_eq!(best(&[e("obs_x264"), e("h264_texture_amf")]), Some("h264_texture_amf"));
        assert_eq!(best(&[e("something")]), Some("something"));
        assert_eq!(best(&[]), None);
    }
}
