//! Records the real screen with the real program, for a few seconds per case. The test program has to be next to
//! LuxReplay.exe and its OBS; the README says how. The replays stay in `test-replays` there, to look at.

use crate::config::{clash, Color, Config, CONTAINERS};
use crate::recorder::{encoders, start_obs};
use libobs_wrapper::capabilities::EncoderKind;
use libobs_wrapper::data::video::ObsVideoInfoBuilder;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

fn folder() -> PathBuf {
    std::env::current_exe().unwrap().with_file_name("test-replays")
}

/// One recorder from start to end, as the tray would use it. Returns the size of the replay.
fn record(name: &str, cfg: &Config, seconds: u64) -> Result<u64, String> {
    let dir = folder().join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("LuxReplay")).unwrap();
    let cfg = Config { save_dir: dir.display().to_string(), ..cfg.clone() };
    std::fs::write(dir.join("LuxReplay").join("settings.json"), serde_json::to_string(&cfg).unwrap()).unwrap();
    let exe = std::env::current_exe().unwrap().with_file_name("LuxReplay.exe");
    let mut child = Command::new(exe).arg(crate::engine::ARG).env("APPDATA", &dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines().map_while(Result::ok).filter(|l| l.starts_with("LuxReplay ") && !l.starts_with("LuxReplay stats "));
    let mut expect = |what: &str| match lines.next() {
        Some(l) if l.starts_with(what) => Ok(l[what.len()..].to_string()),
        other => Err(other.unwrap_or("it ended".into())),
    };
    let result = expect("LuxReplay recording ").and_then(|_| {
        std::thread::sleep(Duration::from_secs(seconds));
        input.write_all(b"save\n").map_err(|e| e.to_string())?;
        let file = expect("LuxReplay saved ")?;
        assert_eq!(Path::new(&file).extension().unwrap().to_str(), Some(cfg.container.as_str()));
        std::fs::metadata(&file).map(|m| m.len()).map_err(|e| e.to_string())
    });
    drop(input);
    let end = child.wait().unwrap();
    result.and_then(|size| if end.success() { Ok(size) } else { Err(format!("ended with {end}")) })
}

/// Everything that isn't called a clash has to work, with every encoder that is offered.
#[test]
#[ignore = "records the screen"]
fn every_combination_on_offer_can_be_saved() {
    let obs = start_obs(ObsVideoInfoBuilder::new().build(), "test.log").unwrap();
    let (video, audio) = (encoders(&obs, EncoderKind::Video).unwrap(), encoders(&obs, EncoderKind::Audio).unwrap());
    drop(obs);
    let base = Config { replay_seconds: 5, height: 480, fps: 30, ..Default::default() };
    let mut cases = Vec::new();
    for v in &video {
        let base = Config { video_encoder: v.0.clone(), ..base.clone() };
        let colors = Color::ALL.map(|color| Config { color, ..base.clone() });
        let containers = CONTAINERS.map(|f| Config { container: f.into(), ..base.clone() });
        cases.extend(colors.into_iter().chain(containers.into_iter().skip(1)).map(|c| (c, v.2.as_str(), "aac")));
    }
    for a in &audio {
        cases.extend(CONTAINERS.map(|f| (Config { audio_encoder: a.0.clone(), container: f.into(), video_encoder: "obs_x264".into(), ..base.clone() }, "h264", a.2.as_str())));
    }
    cases.retain(|(c, v, a)| clash(c, v, a).is_none());
    println!("{} combinations", cases.len());
    let (todo, failed) = (Mutex::new(cases), Mutex::new(Vec::new()));
    std::thread::scope(|s| {
        for _ in 0..3 { // (Windows allows only four captures of a monitor at once)
            s.spawn(|| loop {
                let Some((cfg, ..)) = todo.lock().unwrap().pop() else { return };
                let name = format!("{} {} {} {:?}", cfg.video_encoder, cfg.audio_encoder, cfg.container, cfg.color);
                let result = record(&name, &cfg, 3);
                println!("{name}: {result:?}");
                // A black picture would be smaller.
                if !result.is_ok_and(|size| size > 15_000) {
                    failed.lock().unwrap().push(name);
                }
            });
        }
    });
    let failed = failed.into_inner().unwrap();
    assert!(failed.is_empty(), "{failed:#?}");
}

#[test]
#[ignore = "records the screen"]
fn defaults_with_a_second_track() {
    let cfg = Config { replay_seconds: 5, mic: true, mic_device: "none".into(), mic_own_track: true, ..Default::default() };
    println!("{:?}", record("length", &cfg, 12).unwrap());
}

/// With what the encoders of this PC really have. The file stays in `test-replays`, to read.
#[test]
#[ignore = "needs OBS"]
fn the_file_for_an_ai_and_its_presets_fit_this_pc() {
    use crate::{ask, config::for_recording, hardware, options::{form, Found}, preset};
    let obs = start_obs(ObsVideoInfoBuilder::new().build(), "test-ai.log").unwrap();
    let (video, audio) = (encoders(&obs, EncoderKind::Video).unwrap(), encoders(&obs, EncoderKind::Audio).unwrap());
    let forms: std::collections::HashMap<_, _> = video.iter().chain(&audio).map(|e| (e.0.clone(), form(&obs, &e.0, for_recording(&e.0)).unwrap())).collect();
    for (encoder, f) in &forms {
        let (good, wrong) = preset::check(&f.properties, &for_recording(encoder));
        println!("{encoder}: {} settings, {} recommended, not there: {wrong:?}", f.values.len(), good.len());
    }
    let mut cfg = Config { video_encoder: crate::recorder::best(&video).unwrap().into(), ..Default::default() };
    for e in [cfg.video_encoder.clone(), cfg.audio_encoder.clone()] {
        let (_, wrong) = preset::check(&forms[&e].properties, cfg.settings_of(&e));
        assert!(wrong.is_empty(), "{wrong:?}");
    }
    let found = Found { best: String::new(), video, audio, speakers: vec![], microphones: vec![] };
    let text = ask::text(&hardware::scan(), &cfg, &found, &forms, None);
    std::fs::create_dir_all(folder()).unwrap();
    std::fs::write(folder().join("for-ai.txt"), &text).unwrap();
    println!("{} KB", text.len() / 1024);
}

#[test]
#[ignore = "changes the registry for a moment"]
fn starting_with_windows_can_be_switched() {
    use crate::autostart::{enabled, set};
    assert!(!enabled());
    set(true).unwrap();
    assert!(enabled());
    set(false).unwrap();
    assert!(!enabled());
    set(false).unwrap(); // no error if there is nothing to remove
}
