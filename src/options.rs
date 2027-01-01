//! What can be set, as libobs itself describes it: the encoders of this PC with all of their settings, and the sound
//! devices. Nothing about any encoder is written down in this program, so a new one in OBS needs no change here.
//!
//! The window runs a libobs of its own for this, which records nothing and ends with the window.

use crate::config::Values;
use crate::recorder::{best, encoders, start_obs, words};
use libobs_wrapper::capabilities::{EncoderKind, ListValue, PropertyKind, PropertyMetadata};
use libobs_wrapper::context::ObsContext;
use libobs_wrapper::data::video::ObsVideoInfoBuilder;
use libobs_wrapper::data::{ObsData, ObsDataSetters};
use libobs_wrapper::settings::PropertyValue;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};

/// Name for libobs and for people.
pub type Named = (String, String);

pub struct Found {
    /// With the codec.
    pub video: Vec<(String, String, String)>,
    pub audio: Vec<(String, String, String)>,
    /// What is used until the user picks one.
    pub best: String,
    pub speakers: Vec<Named>,
    pub microphones: Vec<Named>,
}

/// The settings of an encoder while it has certain values: some only make sense together with others.
pub struct Form {
    pub asked: Values,
    pub properties: Vec<PropertyMetadata>,
    pub values: HashMap<String, Value>,
}

pub enum Tell {
    Found(Found),
    Form(String, Form),
    /// Nothing is known about this encoder, and why.
    NoForm(String, String),
    Failed(String),
}

pub struct Options {
    asks: Sender<(String, Values)>,
    pub tells: Receiver<Tell>,
}

impl Options {
    /// `changed` is called after every answer.
    pub fn new(changed: impl Fn() + Send + 'static) -> Options {
        let (asks, todo) = channel::<(String, Values)>();
        let (answer, tells) = channel();
        std::thread::spawn(move || {
            let tell = |t: Tell| {
                let _ = answer.send(t);
                changed();
            };
            // (The size doesn't matter, as nothing is drawn.)
            let video = ObsVideoInfoBuilder::new().base_width(640).base_height(360).output_width(640).output_height(360).fps_num(10).build();
            let obs = match start_obs(video, "window.log").and_then(|o| look(&o).map(|f| (o, f))) {
                Ok((obs, found)) => {
                    tell(Tell::Found(found));
                    obs
                }
                Err(e) => return tell(Tell::Failed(e)),
            };
            while let Ok((encoder, values)) = todo.recv() {
                tell(match form(&obs, &encoder, values) {
                    Ok(f) => Tell::Form(encoder, f),
                    Err(e) => Tell::NoForm(encoder, e),
                });
            }
        });
        Options { asks, tells }
    }

    pub fn ask(&self, encoder: &str, values: &Values) {
        let _ = self.asks.send((encoder.into(), values.clone()));
    }
}

fn look(obs: &ObsContext) -> Result<Found, String> {
    let video = encoders(obs, EncoderKind::Video)?;
    let best = best(&video).ok_or("OBS found no video encoder.")?.to_string();
    Ok(Found { best, video, audio: encoders(obs, EncoderKind::Audio)?, speakers: devices(obs, "wasapi_output_capture")?, microphones: devices(obs, "wasapi_input_capture")? })
}

fn devices(obs: &ObsContext, source: &str) -> Result<Vec<Named>, String> {
    let Some(kind) = obs.source_type(source).map_err(words)? else { return Ok(Vec::new()) };
    let all = kind.properties().map_err(words)?;
    let Some(PropertyKind::List { items, .. }) = all.into_iter().find(|p| p.name == "device_id").map(|p| p.kind) else { return Ok(Vec::new()) };
    Ok(items.into_iter().filter_map(|i| if let ListValue::String(id) = i.value { Some((id, i.name)) } else { None }).collect())
}

fn put(into: &mut ObsData, values: &Values) -> Result<(), String> {
    for (name, v) in values {
        let name = name.as_str();
        match v {
            Value::Bool(b) => into.set_bool(name, *b).map(|_| ()),
            Value::Number(n) if n.is_i64() => into.set_int(name, n.as_i64().unwrap_or_default()).map(|_| ()),
            Value::Number(n) => into.set_double(name, n.as_f64().unwrap_or_default()).map(|_| ()),
            Value::String(s) => into.set_string(name, s.as_str()).map(|_| ()),
            _ => Ok(()),
        }
        .map_err(words)?;
    }
    Ok(())
}

pub fn form(obs: &ObsContext, encoder: &str, asked: Values) -> Result<Form, String> {
    let kind = obs.encoder_type(encoder).map_err(words)?.ok_or(format!("This PC has no encoder {encoder}."))?;
    let mut data = kind.default_settings_mut().map_err(words)?;
    put(&mut data, &asked)?;
    let snapshot = kind.settings_snapshot_for(&data).map_err(words)?;
    let values = snapshot.states().iter().filter_map(|s| Some((s.metadata.name.clone(), json(s.current_value.as_ref()?)?))).collect();
    Ok(Form { asked, properties: snapshot.schema().properties().to_vec(), values })
}

fn json(v: &PropertyValue) -> Option<Value> {
    Some(match v {
        PropertyValue::Boolean(b) => (*b).into(),
        PropertyValue::Integer(i) => (*i).into(),
        PropertyValue::Float(f) => (*f).into(),
        PropertyValue::String(s) => s.as_str().into(),
        _ => return None, // fonts, frame rates and lists of files; no encoder has those
    })
}

/// The value of an entry of a list.
pub fn entry(v: &ListValue) -> Option<Value> {
    Some(match v {
        ListValue::String(s) => s.as_str().into(),
        ListValue::Int(i) => (*i).into(),
        ListValue::Float(f) => (*f).into(),
        ListValue::Bool(b) => (*b).into(),
        ListValue::UnknownFormat(_) => return None,
    })
}

/// The settings that matter most for quality and speed, line by line, in libobs' words.
pub fn in_short(f: &Form) -> Vec<String> {
    fn find<'a>(list: &'a [PropertyMetadata], name: &str) -> Option<&'a PropertyMetadata> {
        list.iter().find_map(|p| match &p.kind {
            PropertyKind::Group { properties, .. } if p.visible => find(properties, name),
            _ => (p.visible && p.name == name).then_some(p),
        })
    }
    // What the value is called in its list, or the value.
    let words = |name: &str| -> Option<String> {
        let (p, v) = (find(&f.properties, name)?, f.values.get(name)?);
        if let PropertyKind::List { items, .. } = &p.kind {
            if let Some(i) = items.iter().find(|i| entry(&i.value).as_ref() == Some(v)) {
                return Some(i.name.clone());
            }
        }
        match v {
            Value::String(s) if s.is_empty() => None,
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        }
    };
    let on = |name: &str| find(&f.properties, name).is_some() && f.values.get(name).and_then(Value::as_bool) == Some(true);
    let join = |parts: Vec<Option<String>>| Some(parts.into_iter().flatten().collect::<Vec<_>>().join(", ")).filter(|s| !s.is_empty());

    let amount = ["cqp", "crf", "target_quality", "icq_quality", "bitrate"].into_iter().find_map(|n| Some(if n == "bitrate" { format!("{} Kbps", words(n)?) } else { words(n)? }));
    let rate = match (words("rate_control"), amount) {
        (Some(r), Some(a)) => Some(format!("{r} {a}")),
        (r, a) => r.or(a),
    };
    let named = |label: &str, name: &str| words(name).filter(|w| !["0", "None", "(None)"].contains(&w.as_str())).map(|w| if w.parse::<f64>().is_ok() { format!("{label} {w}") } else { w });
    let b_frames = words("bf").map(|n| format!("{n} B-frames"));
    [
        join(vec![rate, b_frames, on("lookahead").then(|| "look-ahead".into()), (on("adaptive_quantization") || on("psycho_aq")).then(|| "AQ".into())]),
        join(vec![["preset", "preset2", "target_usage"].into_iter().find_map(|n| named("Preset", n)), named("Tune", "tune")]),
        join(vec![named("Multipass", "multipass")]),
        join(vec![words("x264opts")]),
    ]
    .into_iter()
    .flatten()
    .collect()
}
