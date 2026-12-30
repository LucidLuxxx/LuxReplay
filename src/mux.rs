//! Writes already-encoded packets into a file of the chosen format. No re-encoding, so a save costs
//! one pass of disk writes and almost no CPU.

use crate::encopts::RecordFormat;
use crate::ffmpeg::{AudioStream, CodecParams, Muxer};
use crate::ring::{Packet, HNS};
use std::path::Path;

pub const AUDIO_RATE: i64 = 48_000;

/// 100 ns units -> frames or samples, rounded to the nearest.
fn units(hns: i64, per_second: i64) -> i64 {
    (hns as i128 * per_second as i128 + HNS as i128 / 2).div_euclid(HNS as i128) as i64
}

/// One audio track.
#[derive(Clone, Copy)]
pub struct Sound<'a> {
    pub title: Option<&'a str>,
    pub packets: &'a [Packet],
    pub params: &'a CodecParams,
}

pub fn write_clip(
    path: &Path,
    format: RecordFormat,
    video: &[Packet],
    fps: u32,
    vp: &CodecParams,
    audio: &[Sound],
) -> Result<(), String> {
    if video.is_empty() || !video[0].key {
        return Err("nothing to save yet (no keyframe in the buffer)".into());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    }
    let r = write(path, format, video, fps, vp, audio);
    if r.is_err() {
        remove_clip(path, format);
    }
    r
}

/// Delete a clip with all its files. Also so that no broken one stays behind, e.g. when the disk is full.
pub fn remove_clip(path: &Path, format: RecordFormat) {
    let _ = std::fs::remove_file(path);
    if format == RecordFormat::Hls {
        let stem = path.with_extension("").to_string_lossy().into_owned();
        for n in 0.. {
            if std::fs::remove_file(format!("{stem}_{n:03}.ts")).is_err() {
                break;
            }
        }
    }
}

fn write(
    path: &Path,
    format: RecordFormat,
    video: &[Packet],
    fps: u32,
    vp: &CodecParams,
    audio: &[Sound],
) -> Result<(), String> {
    let start = video[0].pts;
    let end = video.iter().map(|p| p.pts).max().unwrap_or(start) + HNS / fps as i64;

    // Only audio that belongs to the video, so both end together.
    let audio: Vec<Sound> = audio
        .iter()
        .filter_map(|s| {
            let from = s.packets.iter().position(|p| p.pts >= start)?;
            let to = s.packets.iter().rposition(|p| p.pts < end)? + 1;
            (from < to).then(|| Sound { packets: &s.packets[from..to], ..*s })
        })
        .collect();
    // All tracks in one list by time: (stream, first timestamp of the track, packet).
    let mut sound: Vec<(usize, i64, &Packet)> =
        audio.iter().enumerate().flat_map(|(i, s)| s.packets.iter().map(move |p| (i + 1, s.packets[0].pts, p))).collect();
    sound.sort_by_key(|(_, _, p)| p.pts);

    let streams: Vec<AudioStream> = audio.iter().map(|s| AudioStream { params: s.params, title: s.title }).collect();
    let mut mux = Muxer::create(path, format, vp, fps, &streams)?;
    let (mut v, mut a) = (video.iter().peekable(), sound.into_iter().peekable());
    loop {
        let video_next = match (v.peek(), a.peek()) {
            (Some(x), Some((_, _, y))) => x.dts <= y.pts,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => break,
        };
        if video_next {
            let p = v.next().unwrap();
            if p.pts < start {
                continue; // a frame shown before the first keyframe can't be decoded
            }
            let (pts, dts) = (units(p.pts - start, fps as i64), units(p.dts - start, fps as i64));
            mux.write(0, &p.data, pts, dts, p.duration.max(1), p.key)?;
        } else {
            let (stream, first, p) = a.next().unwrap();
            // Counting from the first packet keeps consecutive packets exactly back to back; rounding
            // each one against the video start could shift some by a sample.
            let t = units(first - start, AUDIO_RATE) + units(p.pts - first, AUDIO_RATE);
            mux.write(stream, &p.data, t, t, p.duration, true)?;
        }
    }
    mux.finish()?;
    // FFmpeg only logs it when a segment can't be created; the playlist alone would be worthless.
    if format == RecordFormat::Hls && !Path::new(&format!("{}_000.ts", path.with_extension("").to_string_lossy())).exists() {
        return Err("the video segments could not be written to the save folder".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encopts::{AudioEncoder, EncoderSettings, RateControl, VideoEncoderKind};
    use crate::ffmpeg::{self, AudioEnc, Sent, VideoEncoder};
    use bytes::Bytes;
    use std::path::PathBuf;
    use std::process::Command;
    use std::sync::Arc;

    const W: usize = 640;
    const H: usize = 360;

    fn tool(name: &str) -> Command {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // The test program has no console, so each tool would open a terminal window of its own.
        let mut cmd = Command::new(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("third_party/ffmpeg/tools").join(name));
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd
    }

    fn run(cmd: &mut Command) -> String {
        let out = cmd.output().expect("spawn");
        assert!(out.status.success(), "{:?}\n{}", cmd, String::from_utf8_lossy(&out.stderr));
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
    }

    fn workdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("luxreplay-test-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Something that moves, as NV12 with a row pitch wider than the picture.
    fn picture(n: usize, buf: &mut Vec<u8>) -> usize {
        let pitch = W + 64;
        buf.clear();
        buf.resize(pitch * (H + H / 2), 128);
        for y in 0..H {
            for x in 0..W {
                buf[y * pitch + x] = 16 + ((x + y * 2 + n * 5) % 219) as u8;
            }
        }
        pitch
    }

    /// Timestamps start somewhere arbitrary, like the real clock does.
    const T0: i64 = 987_654_321;

    fn encode_video(s: &EncoderSettings, frames: usize, fps: u32) -> Result<(Vec<Packet>, Arc<CodecParams>), String> {
        let mut enc = VideoEncoder::open(s, W as u32, H as u32, fps, None)?;
        let params = enc.params()?;
        let (mut out, mut buf) = (Vec::new(), Vec::new());
        let at = |k: i64| T0 + (k as i128 * HNS as i128).div_euclid(fps as i128) as i64;
        let mut take = |e: ffmpeg::Encoded| {
            out.push(Packet { pts: at(e.pts), dts: at(e.dts), duration: 1, data: Bytes::copy_from_slice(e.data), key: e.key });
        };
        for n in 0..frames {
            let pitch = picture(n, &mut buf);
            while enc.send_nv12(&buf, pitch, H, n as i64)? == Sent::Full {
                enc.receive(&mut take)?;
            }
            enc.receive(&mut take)?;
        }
        enc.flush();
        enc.receive(&mut take)?;
        Ok((out, params))
    }

    fn encode_audio(kind: AudioEncoder, secs: usize) -> (Vec<Packet>, Arc<CodecParams>) {
        encode_tone(kind, secs, 0.5)
    }

    fn encode_tone(kind: AudioEncoder, secs: usize, level: f32) -> (Vec<Packet>, Arc<CodecParams>) {
        let mut enc = AudioEnc::open(kind, AUDIO_RATE as u32, 192).unwrap();
        let mut out = Vec::new();
        for c in 0..(secs * 48_000 / 1024) {
            let pcm: Vec<f32> = (0..1024)
                .flat_map(|i| {
                    let v = ((c * 1024 + i) as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * level;
                    [v, v]
                })
                .collect();
            enc.encode(&pcm, (c * 1024) as i64, |e| {
                let pts = T0 + e.pts * HNS / AUDIO_RATE;
                out.push(Packet { pts, dts: pts, duration: e.duration, data: Bytes::copy_from_slice(e.data), key: true });
            })
            .unwrap();
        }
        (out, enc.params().unwrap())
    }

    /// Decodes the whole file; returns (codecs, video frames, duration, mean volume in dB).
    fn check(path: &Path) -> (String, u32, f64, f64) {
        let errors = run(tool("ffmpeg").args(["-v", "error", "-i"]).arg(path).args(["-f", "null", "-"]));
        assert!(errors.trim().is_empty(), "{}: {errors}", path.display());
        let codecs = run(tool("ffprobe").args(["-v", "error", "-show_entries", "stream=codec_name", "-of", "csv=p=0"]).arg(path));
        let n = run(tool("ffprobe")
            .args(["-v", "error", "-count_frames", "-select_streams", "v:0", "-show_entries", "stream=nb_read_frames", "-of", "csv=p=0"])
            .arg(path));
        let d = run(tool("ffprobe").args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"]).arg(path));
        let vol = if codecs.split_whitespace().count() > 1 {
            run(tool("ffmpeg").args(["-hide_banner", "-nostats", "-i"]).arg(path).args(["-vn", "-af", "volumedetect", "-f", "null", "-"]))
        } else {
            String::new()
        };
        let vol = vol.split("mean_volume:").nth(1).and_then(|s| s.split_whitespace().next()).and_then(|v| v.parse().ok()).unwrap_or(-99.0);
        let first = |s: &str| s.lines().map(|l| l.trim().trim_end_matches(',')).find(|l| !l.is_empty()).unwrap_or("").to_string();
        (codecs.split_whitespace().collect::<Vec<_>>().join(" "), first(&n).parse().unwrap_or(0), first(&d).parse().unwrap_or(0.0), vol)
    }

    /// How much later than the first picture the sound starts, in ms.
    fn sound_offset_ms(path: &Path) -> f64 {
        let first = |stream: &str| -> f64 {
            let out = run(tool("ffprobe").args(["-v", "error", "-select_streams", stream, "-show_entries", "packet=pts_time", "-of", "csv=p=0"]).arg(path));
            out.lines().filter_map(|l| l.trim().trim_end_matches(',').parse::<f64>().ok()).fold(f64::MAX, f64::min)
        };
        (first("a:0") - first("v:0")) * 1000.0
    }

    fn x264() -> EncoderSettings {
        // B-frames matter here: they make decode and display order differ
        EncoderSettings { keyint_sec: 1, b_frames: 2, preset: "ultrafast".into(), ..EncoderSettings::defaults(VideoEncoderKind::X264) }
    }

    /// Write clips starting at the 2nd keyframe (like a real save) for a list of audio encoders.
    fn try_format(format: RecordFormat) {
        let dir = workdir(format!("{format:?}").as_str()).join("Clips 100% ü");
        let (video, vp) = encode_video(&x264(), 180, 60).unwrap();
        let from = video.iter().enumerate().filter(|(_, p)| p.key).nth(1).unwrap().0;
        for kind in AudioEncoder::ALL.into_iter().filter(|a| format.supports_audio(*a)) {
            let (audio, ap) = encode_audio(kind, 4);
            let path = dir.join(format!("{kind:?}.{}", format.extension()));
            write_clip(&path, format, &video[from..], 60, &vp, &[Sound { title: None, packets: &audio, params: &ap }]).unwrap();
            let (codecs, frames, secs, volume) = check(&path);
            let what = format!("{format:?} + {kind:?}: {codecs}, {frames} frames, {secs} s, {volume} dB");
            assert!(codecs.contains("h264") && codecs.split(' ').any(|c| c.starts_with(&kind.ffmpeg_name().replace("lib", "")[..3])), "{what}");
            assert_eq!(frames, 120, "{what}");
            let start = video[from].pts;
            let expected = (audio.iter().find(|p| p.pts >= start).unwrap().pts - start) as f64 / 10_000.0;
            let offset = sound_offset_ms(&path);
            assert!((offset - expected).abs() < 2.0, "{what}: sound starts {offset:.1} ms after the picture, should be {expected:.1}");
            assert!((1.9..2.2).contains(&secs), "{what}");
            assert!((-10.5..-7.5).contains(&volume), "{what}"); // a -6 dBFS sine has a mean of -9 dB
        }
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn flv_clips_play() {
        try_format(RecordFormat::Flv);
    }
    #[test]
    fn mkv_clips_play() {
        try_format(RecordFormat::Mkv);
    }
    #[test]
    fn mp4_clips_play() {
        try_format(RecordFormat::Mp4);
    }
    #[test]
    fn mov_clips_play() {
        try_format(RecordFormat::Mov);
    }
    #[test]
    fn hybrid_mp4_clips_play() {
        try_format(RecordFormat::HybridMp4);
    }
    #[test]
    fn hybrid_mov_clips_play() {
        try_format(RecordFormat::HybridMov);
    }
    #[test]
    fn fragmented_mp4_clips_play() {
        try_format(RecordFormat::FragmentedMp4);
    }
    #[test]
    fn fragmented_mov_clips_play() {
        try_format(RecordFormat::FragmentedMov);
    }
    #[test]
    fn mpeg_ts_clips_play() {
        try_format(RecordFormat::MpegTs);
    }
    #[test]
    fn hls_clips_play() {
        try_format(RecordFormat::Hls);
    }

    /// A separate microphone: both tracks are there, in order, in sync and with their own content.
    #[test]
    fn two_audio_tracks_work_in_every_format_that_offers_them() {
        let dir = workdir("two-tracks");
        let (video, vp) = encode_video(&x264(), 180, 60).unwrap();
        let from = video.iter().enumerate().filter(|(_, p)| p.key).nth(1).unwrap().0;
        for format in RecordFormat::ALL.into_iter().filter(|f| f.supports_two_audio_tracks()) {
            for kind in AudioEncoder::ALL.into_iter().filter(|a| format.supports_audio(*a)) {
                let (game, gp) = encode_tone(kind, 4, 0.5);
                let (mic, mp) = encode_tone(kind, 4, 0.05);
                let path = dir.join(format!("{format:?}-{kind:?}.{}", format.extension()));
                let tracks = [
                    Sound { title: Some("Desktop"), packets: &game, params: &gp },
                    Sound { title: Some("Microphone"), packets: &mic, params: &mp },
                ];
                write_clip(&path, format, &video[from..], 60, &vp, &tracks).unwrap();
                let (codecs, frames, secs, _) = check(&path);
                let what = format!("{format:?} + {kind:?}: {codecs}, {frames} frames, {secs} s");
                assert_eq!((codecs.split(' ').count(), frames), (3, 120), "{what}");
                let first = |stream: &str| -> f64 {
                    let out = run(tool("ffprobe").args(["-v", "error", "-select_streams", stream, "-show_entries", "packet=pts_time", "-of", "csv=p=0"]).arg(&path));
                    out.lines().filter_map(|l| l.trim().trim_end_matches(',').parse::<f64>().ok()).fold(f64::MAX, f64::min)
                };
                assert!((first("a:0") - first("a:1")).abs() < 0.002, "{what}: tracks are not in sync");
                for (map, range) in [("0:a:0", -10.5..-7.5), ("0:a:1", -30.5..-27.5)] {
                    let out = run(tool("ffmpeg").args(["-hide_banner", "-nostats", "-i"]).arg(&path).args(["-map", map, "-af", "volumedetect", "-f", "null", "-"]));
                    let volume: f64 = out.split("mean_volume:").nth(1).unwrap().split_whitespace().next().unwrap().parse().unwrap();
                    assert!(range.contains(&volume), "{what}: {map} has {volume} dB");
                }
                let info = run(tool("ffprobe").args(["-v", "error", "-select_streams", "a", "-show_entries", "stream_disposition=default:stream_tags", "-of", "compact"]).arg(&path));
                if matches!(format.extension(), "mp4" | "mov" | "mkv") {
                    let lines: Vec<&str> = info.lines().filter(|l| !l.trim().is_empty()).collect();
                    assert!(lines[0].contains("default=1") && lines[0].contains("Desktop"), "{what}: {info}");
                    assert!(lines[1].contains("default=0") && lines[1].contains("Microphone"), "{what}: {info}");
                }
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn hybrid_files_end_up_as_ordinary_mp4() {
        let dir = workdir("hybrid");
        let (video, vp) = encode_video(&x264(), 90, 60).unwrap();
        for (format, fragmented) in [(RecordFormat::HybridMp4, false), (RecordFormat::FragmentedMp4, true)] {
            let path = dir.join(format!("{format:?}.mp4"));
            write_clip(&path, format, &video, 60, &vp, &[]).unwrap();
            // walk the top-level boxes
            let data = std::fs::read(&path).unwrap();
            let (mut pos, mut boxes) = (0usize, Vec::new());
            while pos + 8 <= data.len() {
                let size = u32::from_be_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
                boxes.push(String::from_utf8_lossy(&data[pos + 4..pos + 8]).into_owned());
                pos += match size {
                    0 => break,
                    1 => u64::from_be_bytes(data[pos + 8..pos + 16].try_into().unwrap()) as usize,
                    n => n,
                };
            }
            assert_eq!(boxes.iter().any(|b| b == "moof"), fragmented, "{format:?}: {boxes:?}");
            assert!(boxes.iter().any(|b| b == "moov"));
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Every rate control (and a few special modes) of an encoder makes a clip that decodes.
    fn try_encoder(kind: VideoEncoderKind, extra: &[EncoderSettings]) {
        if kind.is_hardware() && !ffmpeg::encoder_works(kind) {
            eprintln!("{} is not available on this PC, skipping", kind.label());
            return;
        }
        let dir = workdir(&format!("{kind:?}"));
        let base = EncoderSettings { keyint_sec: 1, bitrate_kbps: 4000, max_bitrate_kbps: 6000, ..EncoderSettings::defaults(kind) };
        let mut all: Vec<_> = kind.rate_controls().iter().map(|&rate_control| EncoderSettings { rate_control, ..base.clone() }).collect();
        all.extend(extra.iter().cloned());
        for (i, s) in all.iter().enumerate() {
            let (video, vp) = encode_video(s, 150, 60).unwrap_or_else(|e| panic!("{s:?}: {e}"));
            let keys = video.iter().filter(|p| p.key).count();
            assert!((2..=4).contains(&keys), "{keys} keyframes in 2.5 s: {s:?}");
            assert!(video.windows(2).all(|p| p[0].dts < p[1].dts), "decode order: {s:?}");
            let from = video.iter().enumerate().filter(|(_, p)| p.key).nth(1).unwrap().0;
            for format in [RecordFormat::HybridMp4, RecordFormat::Flv, RecordFormat::MpegTs] {
                if format.supports_video(kind.codec()) {
                    let path = dir.join(format!("{i}.{}", format.extension()));
                    write_clip(&path, format, &video[from..], 60, &vp, &[]).unwrap();
                    let (codec, frames, ..) = check(&path);
                    assert!((85..=95).contains(&frames), "{codec}, {frames} frames in {format:?}: {s:?}");
                }
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn x264_modes_work() {
        try_encoder(VideoEncoderKind::X264, &[]);
    }
    #[test]
    fn svt_av1_modes_work() {
        try_encoder(VideoEncoderKind::SvtAv1, &[]);
    }
    #[test]
    fn aom_av1_modes_work() {
        try_encoder(VideoEncoderKind::AomAv1, &[]);
    }
    #[test]
    fn nvenc_h264_modes_work() {
        let d = EncoderSettings { keyint_sec: 1, ..EncoderSettings::defaults(VideoEncoderKind::NvencH264) };
        try_encoder(VideoEncoderKind::NvencH264, &[
            EncoderSettings { lookahead: true, rate_control: RateControl::Vbr, ..d.clone() },
            EncoderSettings { profile: "baseline".into(), ..d.clone() },
            EncoderSettings { tuning: "ull".into(), rate_control: RateControl::Cbr, ..d.clone() },
            EncoderSettings { b_frames: 4, multipass: "fullres".into(), ..d.clone() },
            d.safe_variant(),
        ]);
    }
    #[test]
    fn nvenc_hevc_modes_work() {
        let d = EncoderSettings { keyint_sec: 1, ..EncoderSettings::defaults(VideoEncoderKind::NvencHevc) };
        try_encoder(VideoEncoderKind::NvencHevc, &[
            EncoderSettings { tuning: "uhq".into(), ..d.clone() },
            EncoderSettings { tuning: "uhq".into(), lookahead: true, rate_control: RateControl::Cqvbr, ..d.clone() },
            EncoderSettings { profile: "main10".into(), ..d.clone() },
            EncoderSettings { b_frames: 0, ..d.clone() },
        ]);
    }
    // One test each, so a crash inside a driver points at the encoder. They pass without doing anything
    // on a PC without the hardware - but then prove that asking for it is harmless.
    #[test]
    fn nvenc_av1_if_present() {
        try_encoder(VideoEncoderKind::NvencAv1, &[]);
    }
    #[test]
    fn amf_h264_if_present() {
        try_encoder(VideoEncoderKind::AmfH264, &[]);
    }
    #[test]
    fn amf_hevc_if_present() {
        try_encoder(VideoEncoderKind::AmfHevc, &[]);
    }
    #[test]
    fn amf_av1_if_present() {
        try_encoder(VideoEncoderKind::AmfAv1, &[]);
    }
    #[test]
    fn qsv_h264_if_present() {
        try_encoder(VideoEncoderKind::QsvH264, &[]);
    }
    #[test]
    fn qsv_hevc_if_present() {
        try_encoder(VideoEncoderKind::QsvHevc, &[]);
    }
    #[test]
    fn qsv_av1_if_present() {
        try_encoder(VideoEncoderKind::QsvAv1, &[]);
    }
}
