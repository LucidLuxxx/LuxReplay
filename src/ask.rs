//! Ask AI: a text file with everything an AI needs to recommend settings for this PC, and to hand them over as presets.
//! LuxReplay sends nothing itself. The user uploads the file to the AI of their choice, and can read it before.

use crate::config::{documents, Config, CONTAINERS};
use crate::hardware::Parts;
use crate::options::{entry, Form, Found};
use crate::overlay::Report;
use crate::preset::Preset;
use libobs_wrapper::capabilities::{PropertyKind, PropertyMetadata};
use std::collections::HashMap;
use std::fmt::Write;
use std::path::PathBuf;

pub const SITES: [(&str, &str); 6] = [
    ("ChatGPT", "https://chatgpt.com/"),
    ("Claude", "https://claude.ai/new"),
    ("Gemini", "https://gemini.google.com/app"),
    ("Copilot", "https://copilot.microsoft.com/"),
    ("Grok", "https://grok.com/"),
    ("Perplexity", "https://www.perplexity.ai/"),
];

/// Its name is how the window of Explorer is found.
pub const FOLDER: &str = "LuxReplay AI";

/// For the chat, if the answer holds nothing that LuxReplay can read.
pub const AGAIN: &str = "LuxReplay can't read your answer, and there are no files to download. Please give me the three presets again, \
all in one code block that I can copy: a JSON array with the three complete presets, each written exactly like the example in the file \
I gave you, with \"format\", \"version\", \"name\", \"description\", \"settings\" and \"encoder_settings\". Don't make files.";

const TASK: &str = "\
# Your task

I use LuxReplay, a Windows app that records my games with OBS's replay buffer (libobs): it keeps the last minutes of the
screen in memory, and a hotkey saves them as a video file. Nothing is streamed.

Please recommend recording settings for my specific hardware, which is listed below. Give me three presets:

1. \"Low Latency\": the smallest possible effect on the game's frame rate, frame times and input latency. Quality may suffer.
2. \"Balanced\": good quality with little effect on the game.
3. \"High Quality\": the best picture this hardware can record without clearly disturbing the game.

The three have to differ clearly from each other. LuxReplay starts with constant quality (CQP or CRF 20) and OBS's defaults for
everything else, so don't just repeat that: choose for my hardware.

For each, explain in two or three sentences why it suits my hardware. If a measurement of my game is included below, use
it. If something about my PC limits recording, tell me. Be honest about what you aren't sure of.

# How to hand over the presets

Put all three into ONE code block, as a JSON array: [ {Low Latency}, {Balanced}, {High Quality} ]. I click its Copy button, and
LuxReplay takes them from the clipboard. This code block is the part that matters most: without it I can't use your answer. A
table or a description of the settings doesn't replace it.

Don't make files, and don't tell me to download anything. LuxReplay doesn't need it.

Rules:

- Strict JSON: no comments, no trailing commas.
- Each of the three is complete by itself. \"format\" and \"version\" have to be exactly as in the example. \"description\" is one short sentence.
- \"encoder_settings\" has one entry for the video encoder and one for the audio encoder that the preset uses, under their ids.
- Use only encoders, settings and values that are listed in this file. LuxReplay leaves out everything else. The ranges
  are what OBS accepts, not what makes sense.
- Write all values of \"settings\" that the example has.
- The replay length and its memory limit are mine to choose, so leave them out. But the replay has to fit into that memory,
  so consider the bitrate that your settings lead to.

# What to tell me at the end

I may never have done anything like this, so end your answer with these steps, in simple words and my language:

1. Click the Copy button at the corner of the code block with the presets. (Without such a button: select all of its text with the
   mouse and press Ctrl+C.)
2. LuxReplay's small window shows the presets by itself. Click Next there.
3. Click Use next to one of them. \"Balanced\" is a good start.

Put the code block right above these steps. Before you answer, check that it is there and holds all three presets in full.
Don't ask me questions before you give me the presets.
";

/// How the values of "settings" are to be written.
fn general() -> String {
    format!(
        "\
- video_encoder, audio_encoder: an id from the lists below
- fps: whole number, 1 to 240
- height: height of the video in pixels, such as 1080 or 720; 0 for the monitor's own. Larger than the monitor's has no effect.
- color: \"Nv12\" (8-bit 4:2:0), \"I444\" (8-bit 4:4:4), \"P010\" (10-bit 4:2:0) or \"Hdr\" (10-bit Rec. 2100 PQ). Not every encoder
  takes each of them, and H.264 takes no 10-bit format.
- full_range: true or false; false is usual for video files
- container: {}. MP4 and MKV take every video encoder; MOV and TS don't take AV1.
- cursor: true or false, whether the mouse cursor is recorded
- force_sdr: true or false, capture an HDR monitor as if it were a normal one
",
        CONTAINERS.map(|c| format!("\"{c}\"")).join(", ")
    )
}

/// One line for each setting of an encoder.
fn describe(out: &mut String, list: &[PropertyMetadata]) {
    for p in list {
        let values = match &p.kind {
            PropertyKind::Group { properties, .. } => {
                describe(out, properties);
                continue;
            }
            PropertyKind::Bool => "true or false".into(),
            PropertyKind::Integer { min, max, suffix, .. } => format!("whole number, {min} to {max}{}", suffix.as_deref().unwrap_or_default()),
            PropertyKind::Float { min, max, suffix, .. } => format!("number, {min} to {max}{}", suffix.as_deref().unwrap_or_default()),
            PropertyKind::List { items, .. } => {
                let one = |v: String, name: &str| if v.trim_matches('"') == name { v } else { format!("{v} ({name})") };
                items.iter().filter(|i| !i.disabled).filter_map(|i| Some(one(entry(&i.value)?.to_string(), &i.name))).collect::<Vec<_>>().join(", ")
            }
            _ => continue, // free text isn't taken from presets of others
        };
        let label = p.description.as_deref().filter(|d| *d != p.name).map_or(String::new(), |d| format!(" ({})", d.replace('\n', " ")));
        let _ = writeln!(out, "- {}{label}: {values}", p.name);
    }
}

pub fn text(pc: &Parts, cfg: &Config, found: &Found, forms: &HashMap<String, Form>, test: Option<&Report>) -> String {
    let mut out = format!("{TASK}\nThis is an example of one complete preset. It holds my current settings:\n\n```json\n");
    let mut example = Preset::of(cfg, crate::preset::EXAMPLE, "One short sentence.");
    for mine in ["replay_seconds", "max_memory_mb", "max_memory_auto"] {
        example.settings.shift_remove(mine);
    }
    // (Free text of mine is nobody's business, and wouldn't be taken back.)
    for v in example.encoder_settings.values_mut() {
        v.retain(|k, _| !k.ends_with("opts"));
    }
    out += &serde_json::to_string_pretty(&example).unwrap_or_default();
    out += "\n```\n\n# My PC\n\n";
    for (what, all) in pc {
        for one in all {
            let _ = writeln!(out, "- {what}: {one}");
        }
    }
    let _ = write!(out, "\n# My replay\n\n- Length: {} seconds\n- Memory it may use: {} MB\n- Microphone recorded: {}\n", cfg.replay_seconds, cfg.memory_mb(), if cfg.mic { "yes" } else { "no" });
    if let [drive, b':', ..] = cfg.save_dir.as_bytes() {
        let _ = writeln!(out, "- Saved to drive {}:", char::from(*drive));
    }
    if let Some(t) = test {
        let _ = write!(out, "\n# A measurement of my game\n\nLuxReplay measured {} on {} for {} seconds without recording and {} seconds with it, while I played. Single runs vary by a few percent.\n\n", t.game, t.when, t.seconds, t.seconds);
        let _ = writeln!(out, "- Recorded with: {}", t.recording.join("; "));
        for (name, f) in [("Without recording", &t.without), ("With recording", &t.with)] {
            let some = |v: Option<f64>, unit: &str| v.map_or("unknown".into(), |v| format!("{v:.1}{unit}"));
            let _ = writeln!(
                out,
                "- {name}: {:.1} FPS on average, 1% low {}, 0.1% low {}, {} micro stutters, longest frame {:.1} ms, GPU 3D load {}, GPU encoder load {}, CPU load {}, lost frames in the video {}",
                f.fps, some(f.low, ""), some(f.low01, ""), f.stutters, f.longest_ms, some(f.gpu_percent, "%"), some(f.encoder_percent, "%"), some(f.cpu_percent, "%"), some(f.lost_percent, "%")
            );
        }
    }
    let _ = write!(out, "\n# What can be set\n\n## settings\n\n{}", general());
    for (kind, list) in [("Video", &found.video), ("Audio", &found.audio)] {
        for (id, name, codec) in list {
            if let Some(f) = forms.get(id) {
                let _ = write!(out, "\n## {kind} encoder \"{id}\": {name} ({codec})\n\n");
                describe(&mut out, &f.properties);
            }
        }
    }
    out
}

/// In the documents, where the upload window of a browser finds it easily. Replaces the last one.
pub fn save(text: &str) -> Result<PathBuf, String> {
    let file = documents().join(FOLDER).join("LuxReplay for AI.txt");
    std::fs::create_dir_all(file.parent().unwrap_or(&file)).and_then(|_| std::fs::write(&file, text)).map_err(|e| format!("The file for the AI could not be saved: {e}"))?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use libobs_wrapper::capabilities::NumberControl;

    #[test]
    fn the_file_has_what_an_ai_needs_and_nothing_private() {
        let mut cfg = Config { video_encoder: "obs_x264".into(), save_dir: "C:/Users/secret".into(), mic_device: "secret".into(), ..Default::default() };
        cfg.settings_of("obs_x264").insert("x264opts".into(), "secret".into());
        let crf = PropertyMetadata {
            name: "crf".into(),
            description: Some("Quality".into()),
            long_description: None,
            enabled: true,
            visible: true,
            kind: PropertyKind::Integer { min: 0, max: 51, step: 1, suffix: None, control: NumberControl::Slider },
        };
        let forms = HashMap::from([("obs_x264".to_string(), Form { asked: Default::default(), properties: vec![crf], values: Default::default() })]);
        let found = Found { video: vec![("obs_x264".into(), "x264".into(), "h264".into())], audio: vec![], best: String::new(), speakers: vec![], microphones: vec![("secret".into(), "secret".into())] };
        let pc = vec![("Graphics card", vec!["RTX".to_string()])];
        let t = text(&pc, &cfg, &found, &forms, None);
        for part in ["Low Latency", "Balanced", "High Quality", "- Graphics card: RTX", "## Video encoder \"obs_x264\": x264 (h264)", "- crf (Quality): whole number, 0 to 51", "\"format\": \"LuxReplay preset\""] {
            assert!(t.contains(part), "{part} isn't in\n{t}");
        }
        assert!(!t.contains("secret"), "{t}");
        // The example is a preset itself.
        let json = t.split("```json").nth(1).unwrap().split("```").next().unwrap();
        assert!(Preset::parse(json).unwrap()[0].1.is_empty());
    }
}
