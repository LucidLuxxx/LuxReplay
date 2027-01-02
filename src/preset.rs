//! Presets: recording settings in a file of their own, `.lrp`, to be used again in other games, shared, or made by an AI.
//!
//! A preset holds how is recorded, not what: no folders, hotkeys, devices, monitor, or whether the microphone is recorded.
//! A file may come from anywhere, so only settings known here are read, and libobs' own list decides what an encoder
//! takes (see `check`).

use crate::config::{dir, for_recording, Config, Values};
use crate::options::entry;
use crate::tray;
use libobs_wrapper::capabilities::{ListType, PropertyKind, PropertyMetadata};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const FORMAT: &str = "LuxReplay preset";
pub const ENDING: &str = "lrp";

/// The settings a preset may have, as in settings.json.
pub const SETTINGS: [&str; 12] =
    ["video_encoder", "audio_encoder", "fps", "height", "color", "full_range", "container", "replay_seconds", "max_memory_mb", "max_memory_auto", "cursor", "force_sdr"];

/// Nobody writes more into one by hand, and nobody else should.
const LARGEST: u64 = 1 << 20;

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
pub struct Preset {
    format: String,
    version: u32,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// What isn't in it stays as it is.
    #[serde(default)]
    pub settings: Values,
    #[serde(default)]
    pub encoder_settings: BTreeMap<String, Values>,
}

impl Preset {
    pub fn of(cfg: &Config, name: &str, description: &str) -> Preset {
        let all = serde_json::to_value(cfg).unwrap_or_default();
        let settings = SETTINGS.iter().map(|s| (s.to_string(), all[s].clone())).collect();
        let encoder_settings = cfg.encoder_settings.iter().filter(|(e, _)| [&cfg.video_encoder, &cfg.audio_encoder].contains(e)).map(|(e, v)| (e.clone(), v.clone())).collect();
        Preset { format: FORMAT.into(), version: 1, name: name.trim().into(), description: description.into(), settings, encoder_settings }
    }

    /// All that are in a text: a file, or an answer of an AI with other words around them. With what was left out of each.
    pub fn parse(text: &str) -> Result<Vec<(Preset, Vec<String>)>, String> {
        let (mut all, mut at, mut wrong) = (Vec::new(), 0, String::new());
        while let Some(start) = text[at..].find('{').map(|i| at + i) {
            let mut json = serde_json::Deserializer::from_str(&text[start..]).into_iter::<Value>();
            at = match json.next() {
                Some(Ok(v)) if v["format"] == FORMAT => {
                    all.push(Preset::from(v)?);
                    start + json.byte_offset()
                }
                Some(Err(e)) if wrong.is_empty() && text.contains(FORMAT) => {
                    wrong = format!(" {e}");
                    start + 1
                }
                _ => start + 1,
            };
        }
        if all.is_empty() { Err(format!("There is no LuxReplay preset in it.{wrong}")) } else { Ok(all) }
    }

    fn from(json: Value) -> Result<(Preset, Vec<String>), String> {
        let mut p: Preset = serde_json::from_value(json).map_err(|e| format!("This preset can't be read: {e}"))?;
        if p.version != 1 {
            return Err("This preset was made for a newer LuxReplay.".into());
        }
        p.name = p.name.chars().filter(|c| !c.is_control()).take(60).collect::<String>().trim().into();
        if p.name.is_empty() {
            p.name = "Preset".into();
        }
        p.description = p.description.chars().filter(|c| !c.is_control()).take(300).collect();
        let mut left_out = Vec::new();
        p.settings.retain(|k, _| {
            let known = SETTINGS.contains(&k.as_str());
            if !known {
                left_out.push(k.clone());
            }
            known
        });
        // Free text for an encoder can name files for it to write (x264 has such options). Not from a stranger.
        for values in p.encoder_settings.values_mut() {
            values.retain(|k, v| {
                let free = ["opts", "options", "path", "file"].iter().any(|e| k.ends_with(e));
                if free && v.as_str() != Some("") {
                    left_out.push(k.clone());
                }
                !free
            });
        }
        Ok((p, left_out))
    }

    /// The configuration with this preset in it. Encoder settings as they are given: see `check`.
    pub fn onto(&self, cfg: &Config) -> (Config, Vec<String>) {
        let (mut c, wrong) = cfg.with(self.settings.clone());
        for e in [c.video_encoder.clone(), c.audio_encoder.clone()] {
            if let Some(given) = self.encoder_settings.get(&e) {
                // What is missing isn't left to libobs, which would take 2500 Kbps.
                let mut values = for_recording(&e);
                values.extend(given.clone());
                c.encoder_settings.insert(e, values);
            }
        }
        c.sanitize();
        (c, wrong)
    }

    /// Everything in it is set already.
    pub fn active(&self, cfg: &Config) -> bool {
        self.onto(cfg).0 == *cfg
    }

    /// The most important things in a few words.
    pub fn summary(&self) -> String {
        let s = |k: &str| self.settings.get(k);
        let mut parts = Vec::new();
        if let Some(h) = s("height").and_then(Value::as_u64) {
            parts.push(if h == 0 { "full resolution".into() } else { format!("{h}p") });
        }
        parts.extend(s("fps").and_then(Value::as_u64).map(|f| format!("{f} fps")));
        if let Some(e) = s("video_encoder").and_then(Value::as_str) {
            parts.push(e.into());
            let v = self.encoder_settings.get(e).cloned().unwrap_or_default();
            let text = |k: &str| v.get(k).map(|v| v.as_str().map_or_else(|| v.to_string(), String::from));
            let amount = match text("rate_control").as_deref() {
                Some("CQP") => text("cqp"),
                Some("CRF") => text("crf"),
                Some("CQVBR") => text("target_quality"),
                Some(_) => text("bitrate").map(|b| format!("{b} Kbps")),
                None => None,
            };
            parts.extend(text("rate_control").map(|r| format!("{r} {}", amount.unwrap_or_default()).trim().to_string()));
        }
        parts.join(", ")
    }
}

/// Keeps what this encoder has and can take, and names the rest.
pub fn check(properties: &[PropertyMetadata], given: &Values) -> (Values, Vec<String>) {
    fn find<'a>(list: &'a [PropertyMetadata], name: &str) -> Option<&'a PropertyKind> {
        list.iter().find_map(|p| match &p.kind {
            PropertyKind::Group { properties, .. } if p.name != name => find(properties, name),
            k => (p.name == name).then_some(k),
        })
    }
    let whole = |v: &Value| v.as_i64().or(v.as_f64().filter(|f| f.fract() == 0.0 && f.abs() < 1e12).map(|f| f as i64));
    let (mut good, mut wrong) = (Map::new(), Vec::new());
    for (name, v) in given {
        let fits = find(properties, name).and_then(|k| match k {
            PropertyKind::Bool => v.as_bool().map(Value::from),
            PropertyKind::Integer { min, max, .. } => whole(v).filter(|n| (*min as i64..=*max as i64).contains(n)).map(Value::from),
            PropertyKind::Float { min, max, .. } => v.as_f64().filter(|n| (*min..=*max).contains(n)).map(Value::from),
            PropertyKind::List { list_type, items, .. } => {
                let same = |e: &Value| e == v || (e.is_i64() && whole(v) == e.as_i64());
                items.iter().filter(|i| !i.disabled).filter_map(|i| entry(&i.value)).find(same).or((*list_type == ListType::Editable && v.is_string()).then(|| v.clone()))
            }
            PropertyKind::Text { .. } => v.as_str().map(Value::from),
            _ => None,
        });
        match fits {
            Some(v) => drop(good.insert(name.clone(), v)),
            None => wrong.push(format!("{name} = {v}")),
        }
    }
    (good, wrong)
}

// ---- files ------------------------------------------------------------------------------------------------

pub fn folder() -> PathBuf {
    dir().join("presets")
}

/// All of them, by name.
pub fn all() -> Vec<(PathBuf, Preset)> {
    let files = std::fs::read_dir(folder()).into_iter().flatten().flatten().map(|e| e.path());
    let mut all: Vec<_> = files.filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ENDING))).filter_map(|p| Some((p.clone(), own(&p)?))).collect();
    all.sort_by_key(|p| p.1.name.to_lowercase());
    all
}

/// One from the folder, with everything in it: what was strange to it was taken out before it got there.
fn own(file: &Path) -> Option<Preset> {
    let p: Preset = serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
    (p.format == FORMAT && p.version == 1).then_some(p)
}

pub fn file_name(name: &str) -> String {
    let clean: String = name.chars().map(|c| if r#"\/:*?"<>|"#.contains(c) || c.is_control() { '_' } else { c }).collect();
    let clean = clean.trim_matches([' ', '.']);
    // (Windows has names of devices, such as CON and NUL.)
    let device = clean.len() <= 4 && ["con", "prn", "aux", "nul", "com", "lpt"].iter().any(|d| clean.to_lowercase().starts_with(d));
    format!("{}{clean}", if device || clean.is_empty() { "Preset " } else { "" }).trim().into()
}

pub fn path_of(name: &str) -> PathBuf {
    folder().join(format!("{}.{ENDING}", file_name(name)))
}

/// Replaces one of the same name.
pub fn save(p: &Preset) -> Result<(), String> {
    let write = || {
        std::fs::create_dir_all(folder())?;
        std::fs::write(path_of(&p.name), serde_json::to_string_pretty(p)?)
    };
    write().map_err(|e| format!("The preset could not be saved: {e}"))
}

/// A copy for someone else.
pub fn export(p: &Preset, to: &Path) -> Result<(), String> {
    let text = serde_json::to_string_pretty(p).map_err(|e| e.to_string())?;
    std::fs::write(to, text).map_err(|e| format!("The preset could not be saved there: {e}"))
}

/// The one in the file for the AI. It isn't an answer.
pub const EXAMPLE: &str = "Example";

/// Takes all in a text over into the folder, beside others of that name. Returns their names there, and says what was done.
/// `from`: the AI that made them, as all of them use the same names.
pub fn import(text: &str, from: Option<&str>) -> Result<(Vec<String>, String), String> {
    let (mut names, mut left_out) = (Vec::new(), Vec::new());
    // (Some chats turn quotes and spaces into nicer ones.)
    let plain = || text.replace(['\u{201c}', '\u{201d}', '\u{201e}'], "\"").replace('\u{a0}', " ");
    for (mut p, out) in Preset::parse(text).or_else(|e| Preset::parse(&plain()).map_err(|_| e))? {
        if from.is_some() && p.name == EXAMPLE {
            continue;
        }
        let same = |b: &Preset| (&p.settings, &p.encoder_settings, &p.description) == (&b.settings, &b.encoder_settings, &b.description);
        if let Some((_, there)) = all().into_iter().find(|(_, b)| same(b)) {
            names.push(there.name);
            continue;
        }
        let name = match from {
            Some(ai) if !p.name.contains(ai) => format!("{} ({ai})", p.name),
            _ => p.name.clone(),
        };
        p.name = name.clone();
        for n in 2.. {
            if !path_of(&p.name).exists() {
                break;
            }
            p.name = format!("{name} {n}");
        }
        save(&p)?;
        names.push(p.name);
        left_out.extend(out);
    }
    let said = format!("Added: {}.{}", names.join(", "), omitted(&left_out));
    Ok((names, said))
}

/// The same with a file; a ZIP archive too, as some AIs pack their files into one.
pub fn import_file(file: &Path, from: Option<&str>) -> Result<(Vec<String>, String), String> {
    use std::io::Read;
    let bytes = match std::fs::metadata(file) {
        Ok(m) if m.len() > LARGEST => return Err("This isn't a LuxReplay preset: it is too large.".into()),
        _ => std::fs::read(file).map_err(|e| format!("{} can't be read: {e}", file.display()))?,
    };
    let mut text = String::new();
    if bytes.starts_with(b"PK") {
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| e.to_string())?;
        for i in 0..archive.len().min(50) {
            let one = archive.by_index(i).map_err(|e| e.to_string())?;
            let mut content = Vec::new();
            if one.take(LARGEST / 16).read_to_end(&mut content).is_ok() {
                text += &String::from_utf8_lossy(&content);
                text.push('\n');
            }
        }
    } else {
        text = String::from_utf8_lossy(&bytes).into();
    }
    import(&text, from)
}

/// What a preset had that isn't used.
pub fn omitted(what: &[String]) -> String {
    if what.is_empty() { String::new() } else { format!(" Left out, as it isn't valid here: {}.", what.join(", ")) }
}

// ---- a double click on a file -----------------------------------------------------------------------------

/// The file that LuxReplay was started with.
pub fn to_open() -> Option<PathBuf> {
    std::env::args_os().nth(1).map(PathBuf::from).filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ENDING)))
}

/// What the window should say about it.
fn note() -> PathBuf {
    dir().join("opened-preset.txt")
}

pub fn open(file: &Path) {
    let said = import_file(file, None).map(|s| s.1);
    let (Ok(text) | Err(text)) = &said;
    let _ = std::fs::create_dir_all(dir());
    let _ = std::fs::write(note(), format!("{}{text}", if said.is_ok() { "+" } else { "-" }));
    tray::open_window();
}

pub fn opened() -> Option<Result<String, String>> {
    let text = std::fs::read_to_string(note()).ok()?;
    let _ = std::fs::remove_file(note());
    Some(if let Some(t) = text.strip_prefix('+') { Ok(t.into()) } else { Err(text.trim_start_matches('-').into()) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use libobs_wrapper::capabilities::NumberControl;
    use serde_json::json;

    fn config() -> Config {
        let mut c = Config { video_encoder: "obs_nvenc_h264_tex".into(), fps: 120, height: 1080, save_dir: "D:/mine".into(), mic: true, ..Default::default() };
        c.settings_of("obs_nvenc_h264_tex").insert("cqp".into(), 17.into());
        c.settings_of("ffmpeg_aac");
        c
    }

    #[test]
    fn a_preset_brings_back_how_was_recorded_and_nothing_else() {
        let c = config();
        let p = Preset::of(&c, " Ranked ", "");
        let text = serde_json::to_string(&p).unwrap();
        assert!(!text.contains("mine") && !text.contains("mic") && !text.contains("hotkey"), "{text}");
        let (read, left_out) = Preset::parse(&text).unwrap().remove(0);
        assert_eq!((&read, left_out.len(), read.name.as_str()), (&p, 0, "Ranked"));
        let other = Config { save_dir: "E:/other".into(), ..Default::default() };
        assert!(p.active(&c) && !p.active(&other));
        let (now, wrong) = p.onto(&other);
        assert!(wrong.is_empty() && now.records_like(&Config { save_dir: "E:/other".into(), mic: false, ..c }));
        assert_eq!(p.summary(), "1080p, 120 fps, obs_nvenc_h264_tex, CQP 17");
    }

    #[test]
    fn an_exported_preset_can_be_read_by_others() {
        let p = Preset::of(&config(), "Ranked: 1/2", "For Apex");
        let file = std::env::temp_dir().join(format!("{} {}.{ENDING}", file_name(&p.name), std::process::id()));
        export(&p, &file).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::remove_file(file).unwrap();
        assert_eq!(Preset::parse(&text).unwrap(), [(p, vec![])]);
    }

    #[test]
    fn an_answer_of_an_ai_is_understood() {
        let text = "Here you go:\n```json\n{\"format\": \"LuxReplay preset\", \"version\": 1, \"name\": \"Balanced\", \"settings\": {\"fps\": 60, \"color\": \"NV12\", \"height\": \"big\", \"save_dir\": \"C:/x\"}, \"encoder_settings\": {\"obs_x264\": {\"crf\": 18, \"x264opts\": \"dump-yuv=C:/x\"}}}\n```\nEnjoy!";
        let (p, left_out) = Preset::parse(text).unwrap().remove(0);
        assert_eq!(left_out, ["save_dir", "x264opts"]);
        let c = Config { video_encoder: "obs_x264".into(), fps: 30, ..Default::default() };
        let (now, wrong) = p.onto(&c);
        assert_eq!((now.fps, now.height, &now.save_dir, wrong), (60, 0, &c.save_dir, vec!["height".to_string()]));
        // What it doesn't say is as LuxReplay recommends it.
        assert_eq!(Value::Object(now.encoder_settings["obs_x264"].clone()), json!({ "rate_control": "CRF", "crf": 18, "keyint_sec": 2 }));
    }

    #[test]
    fn a_whole_answer_can_hold_several() {
        let one = |n: &str| format!(r#"{{"format": "LuxReplay preset", "version": 1, "name": "{n}", "settings": {{"fps": 60}}}}"#);
        let text = format!("Use {{this}}:\n{}\nand {{\n```json\n{}\n```", one("A"), one("B"));
        let names: Vec<String> = Preset::parse(&text).unwrap().into_iter().map(|p| p.0.name).collect();
        assert_eq!(names, ["A", "B"]);
        let array = format!("[{}, {}]", one("A"), one("B"));
        assert_eq!(Preset::parse(&array).unwrap().len(), 2);
        assert!(Preset::parse(&one("A").replace("60", "60,")).unwrap_err().contains("line"), "it says where");
    }

    #[test]
    fn other_files_are_refused() {
        for t in ["", "}{", "{}", "hello", r#"{"format": "x", "version": 1, "name": "a"}"#, r#"{"format": "LuxReplay preset", "version": 2, "name": "a"}"#] {
            assert!(Preset::parse(t).is_err(), "{t}");
        }
    }

    #[test]
    fn only_what_the_encoder_takes_is_kept() {
        let number = PropertyKind::Integer { min: 1, max: 51, step: 1, suffix: None, control: NumberControl::Slider };
        let p = |name: &str, kind| PropertyMetadata { name: name.into(), kind, ..example() };
        let list = [p("cqp", number.clone()), p("bf", number), p("lookahead", PropertyKind::Bool)];
        let given = json!({ "cqp": 20.0, "bf": 99, "lookahead": "yes", "invented": 1 });
        let (good, wrong) = check(&list, given.as_object().unwrap());
        assert_eq!((Value::Object(good), wrong.len()), (json!({ "cqp": 20 }), 3));
    }

    fn example() -> PropertyMetadata {
        PropertyMetadata { name: String::new(), description: None, long_description: None, kind: PropertyKind::Bool, enabled: true, visible: true }
    }

    #[test]
    fn names_become_files() {
        assert_eq!((file_name("a/b: c?"), file_name("NUL"), file_name(" .."), file_name("Console")), ("a_b_ c_".into(), "Preset NUL".into(), "Preset".into(), "Console".to_string()));
        assert!(path_of(r"..\..\evil").parent() == Some(&folder()));
    }
}
