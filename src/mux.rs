//! Writes already-encoded packets straight into an MP4. No re-encoding, so a save
//! costs one pass of disk writes and almost no CPU.

use crate::h264::ParamSets;
use crate::ring::{Packet, HNS};
use mp4::{
    AacConfig, AudioObjectType, AvcConfig, ChannelConfig, MediaConfig, Mp4Config, Mp4Sample, Mp4Writer, SampleFreqIndex,
    TrackConfig, TrackType,
};
use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

pub const VIDEO_TIMESCALE: u32 = 90_000;
pub const AUDIO_RATE: u32 = 48_000;
pub const AAC_FRAME: u32 = 1024;

pub struct VideoParams {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub params: ParamSets,
}

pub struct AudioParams {
    pub bitrate: u32,
}

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

fn video_ticks(rel_hns: i64) -> u64 {
    ((rel_hns.max(0) as i128 * VIDEO_TIMESCALE as i128 + HNS as i128 / 2) / HNS as i128) as u64
}

pub fn write_mp4(
    path: &Path,
    video: &[Packet],
    vp: &VideoParams,
    audio: Option<(&[Packet], &AudioParams)>,
) -> Result<(), String> {
    if video.is_empty() || !video[0].key {
        return Err("nothing to save yet (no keyframe in the buffer)".into());
    }
    if vp.params.sps.len() < 4 || vp.params.pps.is_empty() {
        return Err("encoder never reported its parameter sets".into());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(err)?;
    }
    let file = File::create(path).map_err(err)?;
    let config = Mp4Config {
        major_brand: "isom".parse().map_err(err)?,
        minor_version: 512,
        compatible_brands: vec![
            "isom".parse().map_err(err)?,
            "iso2".parse().map_err(err)?,
            "avc1".parse().map_err(err)?,
            "mp41".parse().map_err(err)?,
        ],
        timescale: 1000,
    };
    let mut w = Mp4Writer::write_start(BufWriter::with_capacity(1 << 20, file), &config).map_err(err)?;

    w.add_track(&TrackConfig {
        track_type: TrackType::Video,
        timescale: VIDEO_TIMESCALE,
        language: "und".into(),
        media_conf: MediaConfig::AvcConfig(AvcConfig {
            width: vp.width as u16,
            height: vp.height as u16,
            seq_param_set: vp.params.sps.clone(),
            pic_param_set: vp.params.pps.clone(),
        }),
    })
    .map_err(err)?;
    let has_audio = audio.map(|(a, _)| !a.is_empty()).unwrap_or(false);
    if let (true, Some((_, ap))) = (has_audio, audio) {
        w.add_track(&TrackConfig {
            track_type: TrackType::Audio,
            timescale: AUDIO_RATE,
            language: "und".into(),
            media_conf: MediaConfig::AacConfig(AacConfig {
                bitrate: ap.bitrate,
                profile: AudioObjectType::AacLowComplexity,
                freq_index: SampleFreqIndex::Freq48000,
                chan_conf: ChannelConfig::Stereo,
            }),
        })
        .map_err(err)?;
    }

    let base = video[0].pts;
    // Video samples with durations derived from real timestamps (WGC only delivers
    // frames when the screen changes, so spacing is not always constant).
    let vticks: Vec<u64> = video.iter().map(|p| video_ticks(p.pts - base)).collect();
    let nominal = (VIDEO_TIMESCALE / vp.fps.max(1)).max(1);
    let vsample = |i: usize| -> Mp4Sample {
        let dur = if i + 1 < video.len() { (vticks[i + 1].saturating_sub(vticks[i])).max(1) as u32 } else { nominal };
        Mp4Sample {
            start_time: vticks[i],
            duration: dur,
            rendering_offset: 0,
            is_sync: video[i].key,
            bytes: video[i].data.clone(),
        }
    };

    // Audio starts at the first frame that overlaps the video start.
    let audio_frames: &[Packet] = match audio {
        Some((a, _)) if has_audio => {
            let frame_hns = AAC_FRAME as i64 * HNS / AUDIO_RATE as i64;
            let first = a.iter().position(|p| p.pts + frame_hns > base).unwrap_or(a.len());
            &a[first..]
        }
        _ => &[],
    };
    let audio_time = |i: usize| -> i64 { audio_frames[i].pts - base };

    let (mut vi, mut ai) = (0usize, 0usize);
    while vi < video.len() || ai < audio_frames.len() {
        let take_video = match (vi < video.len(), ai < audio_frames.len()) {
            (true, true) => (video[vi].pts - base) <= audio_time(ai),
            (true, false) => true,
            _ => false,
        };
        if take_video {
            w.write_sample(1, &vsample(vi)).map_err(err)?;
            vi += 1;
        } else {
            let s = Mp4Sample {
                start_time: ai as u64 * AAC_FRAME as u64,
                duration: AAC_FRAME,
                rendering_offset: 0,
                is_sync: true,
                bytes: audio_frames[ai].data.clone(),
            };
            w.write_sample(2, &s).map_err(err)?;
            ai += 1;
        }
    }
    w.write_end().map_err(err)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::h264::{convert_annexb, split_annexb};
    use bytes::Bytes;
    use std::path::PathBuf;
    use std::process::Command;

    fn have(tool: &str) -> bool {
        Command::new(tool).arg("-version").output().map(|o| o.status.success()).unwrap_or(false)
    }

    fn workdir() -> PathBuf {
        let d = std::env::temp_dir().join("luxreplay-mux-test");
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn run(cmd: &mut Command) -> String {
        let out = cmd.output().expect("spawn");
        assert!(out.status.success(), "{:?}\n{}", cmd, String::from_utf8_lossy(&out.stderr));
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
    }

    /// Real x264 + AAC output goes through the exact same conversion + muxer path as the
    /// Media Foundation encoder output will; ffmpeg then has to decode it cleanly.
    #[test]
    fn muxes_real_h264_and_aac_into_a_decodable_mp4() {
        if !have("ffmpeg") {
            eprintln!("ffmpeg not found, skipping");
            return;
        }
        let dir = workdir();
        let h264 = dir.join("in.h264");
        let aac = dir.join("in.aac");
        let out = dir.join("out.mp4");
        run(Command::new("ffmpeg").args(["-y", "-v", "error", "-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=60", "-t", "4",
            "-c:v", "libx264", "-preset", "veryfast", "-bf", "0", "-g", "120", "-x264-params", "aud=1:repeat-headers=1", "-pix_fmt", "yuv420p", "-f", "h264"])
            .arg(&h264));
        run(Command::new("ffmpeg").args(["-y", "-v", "error", "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000", "-t", "4",
            "-ac", "2", "-c:a", "aac", "-b:a", "128k", "-f", "adts"]).arg(&aac));

        // video access units: a new one starts at each AUD (type 9)
        let raw = std::fs::read(&h264).unwrap();
        let nals = split_annexb(&raw);
        let mut aus: Vec<Vec<u8>> = Vec::new();
        for n in nals {
            if n[0] & 0x1f == 9 {
                aus.push(Vec::new());
            }
            let cur = aus.last_mut().unwrap();
            cur.extend_from_slice(&[0, 0, 0, 1]);
            cur.extend_from_slice(n);
        }
        assert_eq!(aus.len(), 240);
        let mut params = ParamSets::default();
        let mut video = Vec::new();
        for (i, au) in aus.iter().enumerate() {
            let c = convert_annexb(au);
            if let (Some(s), Some(p)) = (c.sps, c.pps) {
                params = ParamSets { sps: s, pps: p };
            }
            video.push(Packet { pts: (i as i64) * HNS / 60, data: Bytes::from(c.avcc), key: c.key });
        }
        assert!(video[0].key && video[120].key && !video[1].key);

        // audio: split ADTS
        let raw = std::fs::read(&aac).unwrap();
        let (mut pos, mut n) = (0usize, 0i64);
        let mut audio = Vec::new();
        while pos + 7 <= raw.len() {
            assert!(raw[pos] == 0xFF && raw[pos + 1] & 0xF0 == 0xF0);
            let len = (((raw[pos + 3] & 3) as usize) << 11) | ((raw[pos + 4] as usize) << 3) | ((raw[pos + 5] as usize) >> 5);
            let hdr = if raw[pos + 1] & 1 == 0 { 9 } else { 7 };
            audio.push(Packet { pts: n * 1024 * HNS / 48000, data: Bytes::copy_from_slice(&raw[pos + hdr..pos + len]), key: true });
            pos += len;
            n += 1;
        }
        assert!(audio.len() > 180);

        // Simulate a save taken from the middle of the buffer (starts on the 2nd keyframe).
        let vslice = &video[120..];
        let vp = VideoParams { width: 1280, height: 720, fps: 60, params };
        write_mp4(&out, vslice, &vp, Some((&audio, &AudioParams { bitrate: 128_000 }))).unwrap();

        let info = run(Command::new("ffprobe").args(["-v", "error", "-show_entries", "stream=codec_name,width,height,nb_frames,duration:format=duration", "-of", "default=nw=1"]).arg(&out));
        eprintln!("{info}");
        assert!(info.contains("codec_name=h264") && info.contains("codec_name=aac"), "{info}");
        assert!(info.contains("width=1280") && info.contains("height=720"));
        let dur: f64 = info.lines().find_map(|l| l.strip_prefix("duration=")).and_then(|v| v.parse().ok()).unwrap();
        assert!((1.9..2.2).contains(&dur), "duration {dur}");
        // full decode, any error output fails the test
        let dec = run(Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(&out).args(["-f", "null", "-"]));
        assert!(dec.trim().is_empty(), "decode errors: {dec}");
        // frame count: 120 video frames in the 2 s slice
        let nb = run(Command::new("ffprobe").args(["-v", "error", "-count_frames", "-select_streams", "v:0", "-show_entries", "stream=nb_read_frames", "-of", "default=nw=1:nk=1"]).arg(&out));
        assert_eq!(nb.trim(), "120");
    }
}
