//! How good do clips look with these encoder settings, and how much work are they? Measured, not guessed: the
//! mini game's pictures are encoded, decoded again and compared with what they were.
//!
//! `db` weights the error like XPSNR: it counts less where a lot of detail or motion hides it, which is how
//! people see it. Without that, adaptive quantization, which moves the error to exactly those places, would
//! look like a loss. `ssim` is the usual measure others publish, unweighted.
//!
//! Hundreds of combinations are tried, so several things go on at once: while one is being encoded, the next
//! encoder starts up (that alone takes 0.1 s) and the previous pictures are decoded and compared. The encoder is
//! only timed while all of that rests, see `Gate`.

use super::scene;
use crate::encopts::{fields, EncoderSettings, RateControl, VideoEncoderKind};
use crate::ffmpeg::{CodecParams, Decoder, Sent, VideoEncoder};
use std::collections::HashMap;
use std::sync::mpsc::{channel, sync_channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Two seconds at 60 fps. (With one, the first picture and the encoder finding its bitrate counted too much.)
const FRAMES: usize = 120;
/// Larger pictures are measured at this size: which settings are better doesn't depend on it.
const MOST_LINES: u32 = 1080;
/// Side of the squares that are weighted as one.
const BLOCK: usize = 32;

/// After this many frames everything else is told to rest...
const HUSH: usize = 24;
/// ...and after this many the timing starts. Until then the encoder has warmed up, and the decoder's threads,
/// which can't be interrupted within a picture, are done.
const TIMED: usize = 40;
/// How many are timed: one whole part of the story, in which a lot moves.
const TIMES: usize = 40;
/// Frames per reading. Encoders hand out frames in groups of up to 4 (B-frames); 12 always is whole groups.
const SPAN: usize = 12;
/// Measure again if the middle half of the readings is spread wider than this, relative to their middle...
const SPREAD: f64 = 0.2;
/// ...until two times agree this well, at most this often.
const AGREE: f64 = 0.05;
const REPEATS: usize = 2;
/// An encoder that takes nothing and gives nothing for so long is stuck.
const STUCK: Duration = Duration::from_secs(5);

/// Lossless only has to prove that it is, with this many pictures. They include the first hard cut.
const PROOF: usize = 48;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub kbps: f64,
    /// Weighted signal-to-noise ratio. Only the difference between two means something.
    pub db: f64,
    /// Of the encoder, per frame of the size asked for.
    pub ms: f64,
    /// Structural similarity of the brightness, 0 to 1: the average, and the worst moments (5th percentile of the pictures).
    pub ssim: f64,
    pub worst: f64,
    /// Share of the time the maximum bitrate held the encoder back.
    pub capped: f64,
}

/// Everything the encoder is told. Settings that make no difference for the rate control aren't in it, so asking
/// for the same thing in other words is noticed too.
type Key = (&'static str, Vec<(String, String)>);
type Packet = (Vec<u8>, i64);

/// The pictures to compare with, and what was found out with them.
pub struct Gallery {
    width: usize,
    height: usize,
    /// The size asked for.
    full: (u32, u32),
    fps: u32,
    /// Of the size asked for.
    share: f64,
    frames: Vec<Vec<u8>>,
    /// Per frame and block.
    weights: Vec<Vec<f64>>,
    known: Mutex<HashMap<Key, Look>>,
    /// By the content of the video. Some settings change nothing at all, such as P1 to P3 of NVENC HEVC.
    judged: Mutex<HashMap<(&'static str, u64), Judged>>,
    /// Does the encoder take the size asked for, if that is larger than what is encoded here?
    takes: Mutex<HashMap<&'static str, Result<(), String>>>,
}

/// One combination, encoded.
struct Take {
    packets: Vec<Packet>,
    params: Arc<CodecParams>,
    ms: f64,
    steady: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Judged {
    error: f64,
    ssim: f64,
    worst: f64,
}

/// Lets the other work happen only while the encoder isn't timed.
#[derive(Default)]
struct Gate {
    /// (rest, how many are at work)
    state: Mutex<(bool, usize)>,
    changed: Condvar,
}

/// Until it is dropped, the rest rests.
struct Quiet<'a>(&'a Gate);

impl Drop for Quiet<'_> {
    fn drop(&mut self) {
        self.0.state.lock().unwrap().0 = false;
        self.0.changed.notify_all();
    }
}

impl Gate {
    /// For work that nobody may start while it is quiet.
    fn enter(&self) {
        let mut state = self.changed.wait_while(self.state.lock().unwrap(), |s| s.0).unwrap();
        state.1 += 1;
    }

    /// For work that belongs to something already going on. (Were it to wait, that would wait for it for ever.)
    fn join(&self) {
        self.state.lock().unwrap().1 += 1;
    }

    fn leave(&self) {
        self.state.lock().unwrap().1 -= 1;
        self.changed.notify_all();
    }

    /// Nothing new starts from now on, and what was going on has finished.
    fn hush(&self) -> Quiet<'_> {
        let mut state: MutexGuard<(bool, usize)> = self.state.lock().unwrap();
        state.0 = true;
        drop(self.changed.wait_while(state, |s| s.1 > 0).unwrap());
        Quiet(self)
    }
}

/// For the thread that starts and ends encoders. Both take a while.
enum Task {
    Open(EncoderSettings),
    Close(VideoEncoder),
}

impl Gallery {
    pub fn new(size: (u32, u32), fps: u32) -> Result<Gallery, String> {
        Self::of(size, fps, &story(fps))
    }

    fn of((width, height): (u32, u32), fps: u32, times: &[f32]) -> Result<Gallery, String> {
        if width < 64 || height < 64 || fps == 0 {
            return Err(format!("{width}x{height} at {fps} fps is too little to compare"));
        }
        let h = height.min(MOST_LINES) / 2 * 2;
        let w = (width as f64 * h as f64 / height as f64 / 2.0).round() as u32 * 2;
        let frames = scene::pictures((w, h), times).map_err(|e| e.message())?;
        let share = (w as f64 * h as f64) / (width as f64 * height as f64);
        let full = (width, height);
        let (width, height) = (w as usize, h as usize);
        let weights = (0..frames.len()).map(|n| weights(&frames[n], &frames[n.saturating_sub(1)], width, height)).collect();
        Ok(Gallery { width, height, full, fps, share, frames, weights, known: Mutex::default(), judged: Mutex::default(), takes: Mutex::default() })
    }

    /// `s` with its bitrates, which are meant for the full size.
    #[cfg(test)]
    pub fn look(&self, s: &EncoderSettings) -> Result<Look, String> {
        self.look_at_all(std::slice::from_ref(s), |_, _| true).pop().unwrap_or(Err("nothing to do".into()))
    }

    /// The same as `look` for each of them, but faster than one after the other. The results are in the order of
    /// `list`; one that the encoder doesn't support is an error and doesn't disturb the rest.
    ///
    /// `each` hears of every result as soon as it is there, with its place in the list (not always in order), on
    /// the thread of the caller. If it returns false, the rest isn't measured any more.
    pub fn look_at_all(&self, list: &[EncoderSettings], mut each: impl FnMut(usize, &Result<Look, String>) -> bool) -> Vec<Result<Look, String>> {
        let mut results: Vec<Result<Look, String>> = vec![Err("stopped".into()); list.len()];
        let mut go_on = true;
        let mut finish = |places: &[usize], result: Result<Look, String>| {
            for &i in places {
                results[i] = result.clone();
                go_on &= each(i, &result);
            }
            go_on
        };
        // Everything once, however often it is asked for.
        let mut todo: Vec<(EncoderSettings, Key, Vec<usize>)> = Vec::new();
        let mut more = true;
        for (i, s) in list.iter().enumerate() {
            let s = self.scaled(s);
            more = match self.key(&s) {
                Err(e) => finish(&[i], Err(e)),
                Ok(key) => {
                    let known = self.known.lock().unwrap().get(&key).copied();
                    if let Some(look) = known {
                        finish(&[i], Ok(look))
                    } else {
                        match todo.iter_mut().find(|t| t.1 == key) {
                            Some(t) => t.2.push(i),
                            None => todo.push((s, key, vec![i])),
                        }
                        more
                    }
                }
            };
            if !more {
                break;
            }
        }
        if !more || todo.is_empty() {
            return results;
        }

        let gate = &Gate::default();
        std::thread::scope(|scope| {
            let (tasks, to_do) = channel::<Task>();
            let (ready, opened) = channel();
            scope.spawn(move || {
                for task in to_do {
                    match task {
                        Task::Open(s) => {
                            let encoder = self.open(&s);
                            gate.leave();
                            if ready.send(encoder).is_err() {
                                return;
                            }
                        }
                        Task::Close(encoder) => {
                            drop(encoder);
                            gate.leave();
                        }
                    }
                }
            });
            let todo = &todo;
            // Only one waits to be judged: two seconds of lossless video take 200 MB.
            let (takes, to_judge) = sync_channel::<(usize, Take)>(1);
            let (verdicts, judged) = channel();
            scope.spawn(move || {
                for (n, take) in to_judge {
                    if verdicts.send((n, self.judge(&todo[n].0, take, gate))).is_err() {
                        return;
                    }
                }
            });

            // (The other thread is only gone if it panicked, and then so will this one at the end of the scope.)
            let hand_over = |task| {
                gate.join();
                let _ = tasks.send(task);
            };
            let mut announce = |(n, result): (usize, Result<Look, String>)| {
                let (_, key, places) = &todo[n];
                if let Ok(look) = &result {
                    self.known.lock().unwrap().insert(key.clone(), *look);
                }
                finish(places, result)
            };
            hand_over(Task::Open(todo[0].0.clone()));
            'all: for n in 0..todo.len() {
                let s = &todo[n].0;
                let mut encoder = opened.recv().unwrap_or(Err("the encoder's thread is gone".into()));
                if encoder.is_err() && n > 0 {
                    // Some graphics cards only run a few encoders at once. By now the previous one has ended.
                    hand_over(Task::Open(s.clone()));
                    encoder = opened.recv().unwrap_or(Err("the encoder's thread is gone".into()));
                }
                // The next one starts up while this one does the frames after the timed ones.
                let mut next = todo.get(n + 1);
                let mut prepare = || {
                    if let Some(next) = next.take() {
                        hand_over(Task::Open(next.0.clone()));
                    }
                };
                let taken = encoder.and_then(|mut encoder| {
                    let take = self.film(&mut encoder, gate, &mut prepare);
                    hand_over(Task::Close(encoder));
                    take
                });
                prepare();
                match taken.map(|take| self.certain(s, take, gate)) {
                    Ok(take) => {
                        let _ = takes.send((n, take));
                    }
                    Err(e) => {
                        if !announce((n, Err(e))) {
                            break 'all;
                        }
                    }
                }
                while let Ok(verdict) = judged.try_recv() {
                    if !announce(verdict) {
                        break 'all;
                    }
                }
            }
            drop((tasks, takes));
            // What was encoded is also worth knowing when the rest was called off.
            for verdict in judged {
                announce(verdict);
            }
        });
        results
    }

    /// With the bitrates for the size that is really encoded.
    fn scaled(&self, s: &EncoderSettings) -> EncoderSettings {
        let less = |kbps: u32| ((kbps as f64 * self.share) as u32).max(crate::encopts::MIN_BITRATE);
        EncoderSettings { bitrate_kbps: less(s.bitrate_kbps), max_bitrate_kbps: less(s.max_bitrate_kbps), ..s.clone() }
    }

    fn key(&self, s: &EncoderSettings) -> Result<Key, String> {
        Ok((s.encoder.ffmpeg_name(), s.options(self.fps)?))
    }

    fn open(&self, s: &EncoderSettings) -> Result<VideoEncoder, String> {
        // What is encoded here can be smaller than the clips, so an encoder may work here that can't make them:
        // no graphics card does H.264 wider than 4096 pixels.
        if self.full.0 as usize > self.width {
            let mut takes = self.takes.lock().unwrap();
            let (w, h) = self.full;
            takes.entry(s.encoder.ffmpeg_name()).or_insert_with(|| VideoEncoder::open(&s.safe_variant(), w, h, self.fps, None).map(drop)).clone()?;
        }
        VideoEncoder::open(s, self.width as u32, self.height as u32, self.fps, None)
    }

    /// Encodes all pictures. The timed part is alone: the others rest from shortly before it until its end, which `timed` hears of.
    fn film(&self, encoder: &mut VideoEncoder, gate: &Gate, mut timed: impl FnMut()) -> Result<Take, String> {
        let params = encoder.params()?;
        let mut packets: Vec<Packet> = Vec::with_capacity(self.frames.len());
        let mut times: Vec<f64> = Vec::with_capacity(self.frames.len());
        let began = Instant::now();
        let mut receive = |encoder: &mut VideoEncoder| {
            encoder.receive(|p| {
                times.push(began.elapsed().as_secs_f64() * 1000.0);
                packets.push((p.data.to_vec(), p.pts));
            })?;
            Ok::<usize, String>(times.len())
        };
        let (mut quiet, mut from, mut count, mut start) = (None, usize::MAX, 0, 0.0);
        for (n, frame) in self.frames.iter().enumerate() {
            if n == HUSH {
                quiet = Some(gate.hush());
            }
            if n == TIMED {
                (from, start) = (count, began.elapsed().as_secs_f64() * 1000.0);
            }
            let waiting = Instant::now();
            while encoder.send_nv12(frame, self.width, self.height, n as i64)? == Sent::Full {
                let before = count;
                count = receive(encoder)?;
                if count == before && waiting.elapsed() > STUCK {
                    return Err("the encoder is stuck".into());
                }
            }
            count = receive(encoder)?;
            // One that holds back a lot of frames only hands them out at the end; then it stays quiet until there.
            if from != usize::MAX && count >= from + TIMES {
                quiet = None;
                timed();
            }
        }
        encoder.flush();
        receive(encoder)?;
        drop(quiet);
        let last = times.last().copied().unwrap_or_default();
        let average = (last - start) / times.len().saturating_sub(from).max(1) as f64;
        let readings = times.get(from..).unwrap_or_default();
        let (ms, steady) = match pace(&readings[..readings.len().min(TIMES + 1)]) {
            Some((ms, spread)) if ms > average / 2.0 => (ms, spread <= SPREAD),
            // It works on all frames at once and hands them out together at the end (SVT-AV1 with a variable bitrate),
            // so only the whole can be timed.
            _ => (last / self.frames.len() as f64, true),
        };
        Ok(Take { packets, params, ms: ms / self.share, steady })
    }

    /// Times it again if something seems to have come in between.
    fn certain(&self, s: &EncoderSettings, mut take: Take, gate: &Gate) -> Take {
        if take.steady {
            return take;
        }
        let mut all = vec![take.ms];
        for _ in 0..REPEATS {
            let again = VideoEncoder::open(s, self.width as u32, self.height as u32, self.fps, None).and_then(|mut e| self.film(&mut e, gate, || ()));
            let Ok(again) = again else { break };
            all.push(again.ms);
            all.sort_by(f64::total_cmp);
            // Disturbances only ever make it slower, so the fastest is right once a second one confirms it.
            if again.steady || all[1] <= all[0] * (1.0 + AGREE) {
                break;
            }
        }
        crate::log!("timed {} times: {:.2?} ms", all.len(), all);
        take.ms = all[0];
        take
    }

    fn judge(&self, s: &EncoderSettings, take: Take, gate: &Gate) -> Result<Look, String> {
        let Take { mut packets, params, ms, .. } = take;
        packets.retain(|p| !p.0.is_empty());
        let sizes: Vec<usize> = packets.iter().map(|p| p.0.len()).collect();
        let kbps = sizes.iter().sum::<usize>() as f64 * 8.0 / 1000.0 * self.fps as f64 / self.frames.len() as f64 / self.share;
        let max = limit(s, self.fps).unwrap_or_default();
        let proven = s.rate_control == RateControl::Lossless && self.is_identical(s.encoder, &packets, &params, gate)?;
        let judged = if proven {
            Judged { error: 0.0, ssim: 1.0, worst: 1.0 }
        } else {
            gate.enter();
            let key = (s.encoder.ffmpeg_name(), fingerprint(&packets));
            gate.leave();
            let known = self.judged.lock().unwrap().get(&key).copied();
            match known {
                Some(j) => j,
                None => {
                    let j = self.compare(s.encoder, &packets, &params, gate)?;
                    self.judged.lock().unwrap().insert(key, j);
                    j
                }
            }
        };
        let pixels = (self.width * self.height * self.frames.len()) as f64;
        let db = 10.0 * (255.0 * 255.0 * pixels / judged.error.max(1.0)).log10();
        Ok(Look { kbps, db, ms, ssim: judged.ssim, worst: judged.worst, capped: capped(&sizes, self.fps, max) })
    }

    /// Decodes; `each` gets the brightness of every picture, its bytes per row, and its number.
    fn decode(&self, kind: VideoEncoderKind, packets: &[Packet], params: &CodecParams, gate: &Gate, mut each: impl FnMut(&[u8], usize, usize)) -> Result<(), String> {
        gate.enter();
        let decoder = Decoder::open(kind, params);
        gate.leave();
        let mut decoder = decoder?;
        let mut seen = vec![false; self.frames.len()];
        let end = (Vec::new(), 0);
        for (data, pts) in packets.iter().chain([&end]) {
            gate.enter();
            let done = decoder.decode(data, *pts, |y, pitch, w, h, n| {
                let n = n as usize;
                if n < seen.len() && !seen[n] && w >= self.width && h >= self.height {
                    seen[n] = true;
                    each(y, pitch, n);
                }
            });
            gate.leave();
            done?;
        }
        let count = seen.iter().filter(|&&s| s).count();
        if count == packets.len().min(self.frames.len()) { Ok(()) } else { Err(format!("{count} of {} pictures came back", packets.len())) }
    }

    /// Are the first pictures exactly what they were?
    fn is_identical(&self, kind: VideoEncoderKind, packets: &[Packet], params: &CodecParams, gate: &Gate) -> Result<bool, String> {
        if packets.len() != self.frames.len() {
            return Err(format!("{} of {} pictures were encoded", packets.len(), self.frames.len()));
        }
        let mut same = true;
        self.decode(kind, &packets[..PROOF.min(packets.len())], params, gate, |y, pitch, n| {
            same = same && self.frames[n].chunks_exact(self.width).take(self.height).zip(y.chunks(pitch)).all(|(a, b)| *a == b[..self.width]);
        })?;
        Ok(same)
    }

    fn compare(&self, kind: VideoEncoderKind, packets: &[Packet], params: &CodecParams, gate: &Gate) -> Result<Judged, String> {
        let helpers = std::thread::available_parallelism().map_or(4, |n| n.get()).div_ceil(2).clamp(1, 8);
        let (jobs, to_do) = channel::<(usize, Vec<u8>)>();
        let to_do = Mutex::new(to_do);
        // Buffers go round. When none is left, the decoder has to wait.
        let (back, buffers) = channel::<Vec<u8>>();
        for _ in 0..helpers * 2 {
            let _ = back.send(vec![0; self.width * self.height]);
        }
        let mut found: Vec<(usize, f64, f64)> = std::thread::scope(|scope| {
            let work = || {
                let mut found = Vec::new();
                loop {
                    let job = to_do.lock().unwrap().recv();
                    let Ok((n, got)) = job else { return found };
                    let (want, width, height) = (&self.frames[n], self.width, self.height);
                    found.push((n, weighted_error(want, &got, width, width, height, &self.weights[n]), ssim(want, &got, width, width, height)));
                    let _ = back.send(got);
                    gate.leave();
                }
            };
            let threads: Vec<_> = (0..helpers).map(|_| scope.spawn(work)).collect();
            let decoded = self.decode(kind, packets, params, gate, |y, pitch, n| {
                let Ok(mut copy) = buffers.recv() else { return };
                for (to, from) in copy.chunks_exact_mut(self.width).zip(y.chunks(pitch)) {
                    to.copy_from_slice(&from[..self.width]);
                }
                gate.join();
                let _ = jobs.send((n, copy));
            });
            drop(jobs);
            let found = threads.into_iter().flat_map(|t| t.join().unwrap_or_default()).collect();
            decoded.map(|_| found)
        })?;
        if found.len() != self.frames.len() {
            return Err(format!("{} of {} pictures came back", found.len(), self.frames.len()));
        }
        found.sort_by_key(|f| f.0);
        let mut ssims: Vec<f64> = found.iter().map(|f| f.2).collect();
        let average = ssims.iter().sum::<f64>() / ssims.len() as f64;
        Ok(Judged { error: found.iter().map(|f| f.1).sum(), ssim: average, worst: percentile(&mut ssims, 0.05) })
    }
}

/// Tells two videos apart. Quick, not secure.
fn fingerprint(packets: &[Packet]) -> u64 {
    let mix = |h: u64, v: u64| (h ^ v).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(29);
    packets.iter().fold(0, |h, (data, pts)| {
        let mut chunks = data.chunks_exact(8);
        let h = chunks.by_ref().fold(mix(mix(h, data.len() as u64), *pts as u64), |h, c| mix(h, u64::from_le_bytes(c.try_into().unwrap_or_default())));
        chunks.remainder().iter().fold(h, |h, &b| mix(h, b as u64))
    })
}

/// Milliseconds per frame, from when each one was finished, and how unsteady that was. The average of the middle half
/// of all readings: a hiccup of the PC lands in the others.
fn pace(times: &[f64]) -> Option<(f64, f64)> {
    let mut all: Vec<f64> = times.iter().zip(times.get(SPAN..)?).map(|(a, b)| (b - a) / SPAN as f64).collect();
    if all.len() < 8 {
        return None;
    }
    all.sort_by(f64::total_cmp);
    let middle = &all[all.len() / 4..all.len() - all.len() / 4];
    let ms = middle.iter().sum::<f64>() / middle.len() as f64;
    (ms > 0.0).then(|| (ms, (middle[middle.len() - 1] - middle[0]) / ms))
}

/// The value that this share of all is at or below.
fn percentile(values: &mut [f64], share: f64) -> f64 {
    values.sort_by(f64::total_cmp);
    let place = (values.len() as f64 * share).ceil() as usize;
    values.get(place.max(1) - 1).copied().unwrap_or_default()
}

/// Maximum bitrate in bits per second, exactly as the encoder gets it. None if its rate control has no maximum to
/// change: with a constant bitrate it always is at it.
fn limit(s: &EncoderSettings, fps: u32) -> Option<f64> {
    if !fields(s.encoder, s.rate_control).max_bitrate {
        return None;
    }
    // (The user's own options come last and win.)
    s.options(fps).ok()?.iter().rev().find(|o| o.0 == "maxrate")?.1.parse().ok()
}

/// Share of the time an encoder was held back by its maximum bitrate, from the sizes of the pictures.
fn capped(sizes: &[usize], fps: u32, max: f64) -> f64 {
    let window = ((fps as f64 * 0.4 / 12.0).round() as usize).clamp(1, 4) * 12;
    if max <= 0.0 || sizes.len() < window {
        return 0.0;
    }
    let rates = sizes.windows(window).map(|w| w.iter().sum::<usize>() as f64 * 8.0 * fps as f64 / window as f64);
    let all = sizes.len() - window + 1;
    rates.filter(|&r| r >= max * 0.95).count() as f64 / all as f64
}

/// Structural similarity (Wang et al. 2004) of the brightness, averaged over 8x8 windows 4 pixels apart, like in x264 and FFmpeg.
/// Up to 3 pixels at the right and bottom are left out if the size isn't a multiple of 4.
fn ssim(want: &[u8], got: &[u8], pitch: usize, width: usize, height: usize) -> f64 {
    let (columns, rows) = (width / 4, height / 4);
    if columns < 2 || rows < 2 {
        return if want == got { 1.0 } else { 0.0 };
    }
    let (mut above, mut here) = (Squares::new(columns), Squares::new(columns));
    let mut total = 0.0;
    for row in 0..rows {
        std::mem::swap(&mut above, &mut here);
        here.add_up(&want[row * 4 * width..], width, &got[row * 4 * pitch..], pitch);
        if row > 0 {
            total += above.similarity(&here);
        }
    }
    total / ((columns - 1) * (rows - 1)) as f64
}

/// Sums over the 4x4 squares of one row of them: both brightnesses, their squares together, and their product.
/// One list for each, and simple loops over them, because the compiler turns those into SIMD instructions.
struct Squares {
    a: Vec<i32>,
    b: Vec<i32>,
    both: Vec<i32>,
    product: Vec<i32>,
    /// The same for every column of pixels.
    pixels: [Vec<i32>; 2],
    light: [Vec<u16>; 2],
}

impl Squares {
    fn new(columns: usize) -> Squares {
        let list = |n: usize| vec![0i32; n];
        let light = || vec![0u16; columns * 4];
        Squares { a: list(columns), b: list(columns), both: list(columns), product: list(columns), pixels: [list(columns * 4), list(columns * 4)], light: [light(), light()] }
    }

    fn add_up(&mut self, a: &[u8], a_pitch: usize, b: &[u8], b_pitch: usize) {
        let width = self.a.len() * 4;
        let ([both, product], [light_a, light_b]) = (&mut self.pixels, &mut self.light);
        both.fill(0);
        product.fill(0);
        light_a.fill(0);
        light_b.fill(0);
        for y in 0..4 {
            let (a, b) = (&a[y * a_pitch..][..width], &b[y * b_pitch..][..width]);
            for ((sum, &a), &b) in both.iter_mut().zip(a).zip(b) {
                // (255 squared just fits into 16 bits, and those multiply twice as fast.)
                *sum += (a as u16 * a as u16) as i32 + (b as u16 * b as u16) as i32;
            }
            for ((sum, &a), &b) in product.iter_mut().zip(a).zip(b) {
                *sum += (a as u16 * b as u16) as i32;
            }
            for (sum, &a) in light_a.iter_mut().zip(a) {
                *sum += a as u16;
            }
            for (sum, &b) in light_b.iter_mut().zip(b) {
                *sum += b as u16;
            }
        }
        for (to, four) in [(&mut self.both, both), (&mut self.product, product)] {
            for (to, p) in to.iter_mut().zip(four.chunks_exact(4)) {
                *to = p[0] + p[1] + p[2] + p[3];
            }
        }
        for (to, four) in [(&mut self.a, light_a), (&mut self.b, light_b)] {
            for (to, p) in to.iter_mut().zip(four.chunks_exact(4)) {
                *to = p[0] as i32 + p[1] as i32 + p[2] as i32 + p[3] as i32;
            }
        }
    }

    /// Sum over all windows of this row and the next. Everything is an integer up to the end, so a window that is
    /// the same in both pictures gives exactly 1.
    fn similarity(&self, next: &Squares) -> f64 {
        const C1: f32 = 0.01 * 0.01 * 255.0 * 255.0 * 64.0 * 64.0;
        const C2: f32 = 0.03 * 0.03 * 255.0 * 255.0 * 64.0 * 64.0;
        let n = self.a.len();
        let window = |x: usize, up: &[i32], down: &[i32]| up[x] + up[x + 1] + down[x] + down[x + 1];
        let (a0, a1, b0, b1) = (&self.a[..n], &next.a[..n], &self.b[..n], &next.b[..n]);
        let (s0, s1, p0, p1) = (&self.both[..n], &next.both[..n], &self.product[..n], &next.product[..n]);
        let mut all = [0f32; 64];
        let mut total = 0.0;
        for start in (0..n - 1).step_by(64) {
            let count = (n - 1 - start).min(64);
            for (i, v) in all[..count].iter_mut().enumerate() {
                let x = start + i;
                let (a, b) = (window(x, a0, a1), window(x, b0, b1));
                let (lights, light) = (a * a + b * b, a * b);
                let (spread, shared) = (window(x, s0, s1) * 64 - lights, window(x, p0, p1) * 64 - light);
                *v = ((2 * light) as f32 + C1) * ((2 * shared) as f32 + C2) / ((lights as f32 + C1) * (spread as f32 + C2));
            }
            total += all[..count].iter().sum::<f32>() as f64;
        }
        total
    }
}

/// What the pictures show: a calm part, and after hard cuts fast action.
fn story(fps: u32) -> Vec<f32> {
    let part = FRAMES / 3;
    let at = |n: usize| (n % part) as f32 / fps as f32;
    (0..part * 3).map(|n| match n / part {
        0 => 3.0 + at(n) * 0.15,
        1 => 11.0 + at(n),
        _ => 20.0 + at(n),
    }).collect()
}

/// How much an error in each block is seen.
fn weights(now: &[u8], before: &[u8], width: usize, height: usize) -> Vec<f64> {
    let mut all = Vec::with_capacity(width.div_ceil(BLOCK) * height.div_ceil(BLOCK));
    for top in (0..height).step_by(BLOCK) {
        for left in (0..width).step_by(BLOCK) {
            let (mut activity, mut count) = (0u64, 0u64);
            for y in top.max(1)..(top + BLOCK).min(height - 1) {
                for x in left.max(1)..(left + BLOCK).min(width - 1) {
                    let i = y * width + x;
                    let at = |i: usize| now[i] as i32;
                    let detail = (4 * at(i) - at(i - 1) - at(i + 1) - at(i - width) - at(i + width)).unsigned_abs();
                    activity += detail as u64 + 2 * now[i].abs_diff(before[i]) as u64;
                    count += 1;
                }
            }
            // (The constant only keeps flat areas from counting for everything.)
            all.push(16.0 / (activity as f64 / count.max(1) as f64).max(2.0));
        }
    }
    all
}

fn weighted_error(want: &[u8], got: &[u8], pitch: usize, width: usize, height: usize, weights: &[f64]) -> f64 {
    let columns = width.div_ceil(BLOCK);
    let mut sums = vec![0u64; weights.len()];
    for y in 0..height {
        let (a, b) = (&want[y * width..][..width], &got[y * pitch..][..width]);
        let row = &mut sums[y / BLOCK * columns..][..columns];
        for ((a, b), sum) in a.chunks(BLOCK).zip(b.chunks(BLOCK)).zip(row) {
            *sum += a.iter().zip(b).map(|(a, b)| (a.abs_diff(*b) as u32).pow(2)).sum::<u32>() as u64;
        }
    }
    sums.iter().zip(weights).map(|(s, w)| *s as f64 * w).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encopts::{RateControl, VideoEncoderKind};

    #[test]
    fn errors_count_less_where_they_are_hidden() {
        let (w, h) = (64, 32);
        // the left half is flat, the right one full of detail
        let picture: Vec<u8> = (0..w * h).map(|i| if i % w < 32 { 100 } else { (i * 7919 % 251) as u8 }).collect();
        let weights = weights(&picture, &picture, w, h);
        assert!(weights[0] > weights[1] * 5.0, "{weights:?}");
        assert_eq!(weighted_error(&picture, &picture, w, w, h, &weights), 0.0);
        let spoiled = |from: usize| picture.iter().enumerate().map(|(i, &v)| if (i % w) / 32 == from { v.saturating_sub(3) } else { v }).collect::<Vec<u8>>();
        let error = |p: &[u8]| weighted_error(&picture, p, w, w, h, &weights);
        assert!(error(&spoiled(0)) > error(&spoiled(1)) * 4.0);
    }

    /// Noise that is the same every time.
    fn noise(width: usize, height: usize) -> Vec<u8> {
        (0..width * height).map(|i| ((i as u32).wrapping_mul(2_654_435_761) >> 13) as u8).collect()
    }

    #[test]
    fn similarity_is_one_for_the_same_picture_and_drops_with_what_is_seen() {
        let (w, h) = (66, 43); // (not a multiple of 4 or of the 64 windows done at once)
        let picture = noise(w, h);
        assert_eq!(ssim(&picture, &picture, w, w, h), 1.0);
        for v in [0, 255] {
            assert_eq!(ssim(&vec![v; w * h], &vec![v; w * h], w, w, h), 1.0);
        }
        // rows with something else behind them, like a decoder's
        let wide: Vec<u8> = picture.chunks(w).flat_map(|row| row.iter().copied().chain([9; 14])).collect();
        assert_eq!(ssim(&picture, &wide, w + 14, w, h), 1.0);
        let changed = |f: &dyn Fn(usize, u8) -> u8| ssim(&picture, &picture.iter().enumerate().map(|(i, &v)| f(i, v)).collect::<Vec<u8>>(), w, w, h);
        let a_little = changed(&|i, v| if i % 2 == 0 { v.saturating_add(4) } else { v.saturating_sub(4) });
        let blurred = changed(&|_, v| v / 2 + 64);
        assert!(a_little > 0.98 && a_little < 1.0, "{a_little}");
        assert!(blurred < 0.9 && blurred > 0.5, "{blurred}");
        assert!(changed(&|_, v| 255 - v) < -0.9, "the opposite");
    }

    /// Two flat pictures have no structure, so only the brightness counts, and that can be worked out by hand. So can the
    /// structure of a checkerboard compared with a paler one.
    #[test]
    fn similarity_matches_the_formula() {
        let (w, h) = (32, 16);
        let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-5, "{a} {b}");
        let (c1, c2) = (2.55 * 2.55, 7.65 * 7.65);
        near(ssim(&vec![100; w * h], &vec![120; w * h], w, w, h), (2.0 * 100.0 * 120.0 + c1) / (100.0 * 100.0 + 120.0 * 120.0 + c1));
        let board = |by: i32| (0..w * h).map(|i| (128 + if (i % w + i / w) % 2 == 0 { by } else { -by }) as u8).collect::<Vec<u8>>();
        near(ssim(&board(40), &board(10), w, w, h), (2.0 * 40.0 * 10.0 + c2) / (40.0 * 40.0 + 10.0 * 10.0 + c2));
    }

    #[test]
    fn the_worst_moments_are_the_lowest_twentieth() {
        let mut values: Vec<f64> = (1..=120).rev().map(|v| v as f64).collect();
        assert_eq!(percentile(&mut values, 0.05), 6.0);
        assert_eq!(percentile(&mut [3.0], 0.05), 3.0);
        assert_eq!(percentile(&mut [0.9, 0.5], 0.05), 0.5);
        assert_eq!(percentile(&mut [], 0.05), 0.0);
    }

    #[test]
    fn a_bitrate_that_stays_at_the_maximum_is_capped() {
        // 40 Mbps at 60 fps are 83 kB per frame; with B-frames that is one large and two small ones
        let group = |scale: f64| [150_000.0, 60_000.0, 40_000.0].map(|v| (v * scale) as usize);
        let run = |scale: f64, groups: usize| std::iter::repeat_n(group(scale), groups).flatten().collect::<Vec<usize>>();
        let max = 40_000_000.0;
        assert_eq!(capped(&run(1.0, 40), 60, max), 1.0);
        assert_eq!(capped(&run(1.0, 40), 60, 500_000_000.0), 0.0);
        assert_eq!(capped(&run(0.8, 40), 60, max), 0.0);
        // the same sizes are half the bitrate at half the frame rate
        assert_eq!(capped(&run(1.0, 40), 30, max), 0.0);
        assert_eq!(capped(&run(2.0, 40), 30, max), 1.0);
        // calm at first, then at the maximum
        let half = capped(&[run(0.3, 20), run(1.05, 20)].concat(), 60, max);
        assert!((0.4..0.7).contains(&half), "{half}");
        // a large first picture alone isn't it
        let mut calm = run(0.4, 40);
        calm[0] = 700_000;
        assert_eq!(capped(&calm, 60, max), 0.0);
        assert_eq!(capped(&run(1.0, 40), 60, 0.0), 0.0, "no maximum");
        assert_eq!(capped(&[], 60, max), 0.0);
    }

    #[test]
    fn only_rate_controls_with_a_maximum_have_one() {
        let of = |kind, rate_control| limit(&EncoderSettings { rate_control, bitrate_kbps: 25_000, max_bitrate_kbps: 40_000, ..EncoderSettings::defaults(kind) }, 60);
        for kind in VideoEncoderKind::ALL {
            for &rc in kind.rate_controls() {
                let expected = fields(kind, rc).max_bitrate.then_some(40_000_000.0);
                assert_eq!(of(kind, rc), expected, "{kind:?} {rc:?}");
            }
        }
        assert_eq!(of(VideoEncoderKind::NvencH264, RateControl::Lossless), None);
    }

    #[test]
    fn a_hiccup_does_not_change_the_time_per_frame() {
        // three frames at once every 15 ms
        let mut times: Vec<f64> = (0..41).map(|n| (n / 3) as f64 * 15.0).collect();
        let (ms, spread) = pace(&times).unwrap();
        assert!((ms - 5.0).abs() < 0.01 && spread < 0.01, "{ms} {spread}");
        times.iter_mut().skip(36).for_each(|t| *t += 80.0);
        let (ms, _) = pace(&times).unwrap();
        assert!((ms - 5.0).abs() < 0.01, "{ms}");
        // half the time something was in the way: that shows
        let slow: Vec<f64> = (0..41).map(|n| if n < 20 { n as f64 * 5.0 } else { n as f64 * 9.0 - 80.0 }).collect();
        assert!(pace(&slow).unwrap().1 > SPREAD);
        assert_eq!(pace(&[1.0; 41]), None, "all at once");
        assert_eq!(pace(&times[..15]), None, "too few");
    }

    #[test]
    fn nothing_else_runs_while_it_is_quiet() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
        let (gate, stop, busy, done) = (Gate::default(), AtomicBool::new(false), AtomicUsize::new(0), AtomicUsize::new(0));
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    while !stop.load(SeqCst) {
                        gate.enter();
                        busy.fetch_add(1, SeqCst);
                        std::thread::yield_now();
                        busy.fetch_sub(1, SeqCst);
                        done.fetch_add(1, SeqCst);
                        gate.leave();
                    }
                });
            }
            for _ in 0..20 {
                let before = done.load(SeqCst);
                while done.load(SeqCst) == before {
                    std::thread::yield_now();
                }
                let quiet = gate.hush();
                let at = done.load(SeqCst);
                std::thread::sleep(Duration::from_millis(1));
                // (No assertion in here: the others would wait for ever.)
                let fine = busy.load(SeqCst) == 0 && done.load(SeqCst) == at;
                drop(quiet);
                if !fine {
                    stop.store(true, SeqCst);
                }
                assert!(fine);
            }
            stop.store(true, SeqCst);
        });
    }

    fn hardware() -> Option<VideoEncoderKind> {
        crate::ffmpeg::load().unwrap();
        [VideoEncoderKind::NvencH264, VideoEncoderKind::AmfH264, VideoEncoderKind::QsvH264].into_iter().find(|&k| crate::ffmpeg::encoder_works(k))
    }

    /// Also the way to see how settings compare: `cargo test looks -- --nocapture`
    #[test]
    fn more_bits_and_more_effort_look_better() {
        let hardware = hardware();
        let g = Gallery::new((640, 360), 60).unwrap();
        for kind in hardware.into_iter().chain([VideoEncoderKind::X264]) {
            let base = EncoderSettings { rate_control: RateControl::Vbr, bitrate_kbps: 4_000, max_bitrate_kbps: 6_000, ..EncoderSettings::defaults(kind) };
            let more = EncoderSettings { bitrate_kbps: 8_000, max_bitrate_kbps: 12_000, ..base.clone() };
            let light = EncoderSettings { preset: kind.presets()[0].0.into(), ..base.clone() };
            let list = [base.clone(), more, base.clone(), light];
            let mut heard = Vec::new();
            let all = g.look_at_all(&list, |i, l| {
                eprintln!("{} {} at {}: {l:?}", kind.label(), list[i].preset, list[i].bitrate_kbps);
                heard.push(i);
                true
            });
            heard.sort();
            assert_eq!(heard, [0, 1, 2, 3], "every one is announced once");
            assert_eq!(all[0], all[2], "the same request, the same answer");
            let [normal, more, _, light] = [0, 1, 2, 3].map(|i| all[i].clone().unwrap());
            assert_eq!(g.look(&base), Ok(normal));
            assert!(more.kbps > normal.kbps * 1.3 && more.db > normal.db + 0.5 && more.ssim > normal.ssim, "{normal:?} {more:?}");
            assert!(light.db - normal.db < 6.0 * (light.kbps / normal.kbps).log2().max(0.0) + 0.1, "{light:?} {normal:?}");
            for l in [normal, more, light] {
                assert!(l.ms > 0.0 && l.worst <= l.ssim && l.ssim < 1.0 && l.worst > 0.3, "{l:?}");
            }
            if kind.is_hardware() {
                // Whether anything else is going on makes no difference for the picture.
                let alone = Gallery::new((640, 360), 60).unwrap().look(&base).unwrap();
                assert_eq!(Look { ms: 0.0, ..alone }, Look { ms: 0.0, ..normal });
            }
        }
    }

    #[test]
    fn a_maximum_that_binds_is_noticed() {
        let Some(kind) = hardware().filter(|k| fields(*k, RateControl::Cqvbr).max_bitrate) else { return };
        let g = Gallery::new((640, 360), 60).unwrap();
        let at = |max| EncoderSettings { rate_control: RateControl::Cqvbr, target_quality: 12, max_bitrate_kbps: max, ..EncoderSettings::defaults(kind) };
        let all = g.look_at_all(&[at(6_000), at(500_000)], |_, _| true);
        let (tight, wide) = (all[0].clone().unwrap(), all[1].clone().unwrap());
        eprintln!("{tight:?} {wide:?}");
        assert!(wide.kbps > tight.kbps * 1.5 && tight.capped > 0.8 && wide.capped == 0.0, "{tight:?} {wide:?}");
    }

    /// Whatever this PC has, asking for anything must end in an answer or an error.
    #[test]
    fn everything_can_be_asked_for() {
        crate::ffmpeg::load().unwrap();
        let g = Gallery::new((480, 270), 30).unwrap();
        let mut list = Vec::new();
        for kind in VideoEncoderKind::ALL {
            for &rate_control in kind.rate_controls() {
                list.push(EncoderSettings { rate_control, lookahead: true, bitrate_kbps: 4_000, max_bitrate_kbps: 6_000, ..EncoderSettings::defaults(kind) });
            }
            if kind.profiles().iter().any(|p| p.0 == "main10") {
                list.push(EncoderSettings { profile: "main10".into(), ..EncoderSettings::defaults(kind) });
            }
            list.push(EncoderSettings { preset: "no such thing".into(), ..EncoderSettings::defaults(kind) });
        }
        list.push(EncoderSettings { custom: "broken".into(), ..EncoderSettings::defaults(VideoEncoderKind::X264) });
        let all = g.look_at_all(&list, |_, _| true);
        for (s, l) in list.iter().zip(&all) {
            eprintln!("{} {:?} {}: {l:?}", s.encoder.label(), s.rate_control, s.profile);
            match l {
                Ok(l) => {
                    assert!([l.kbps, l.db, l.ms, l.ssim, l.worst, l.capped].iter().all(|v| v.is_finite()) && l.kbps > 0.0 && l.ms > 0.0 && l.worst > 0.3, "{l:?}");
                    assert!((0.0..=1.0).contains(&l.capped) && (l.capped == 0.0 || fields(s.encoder, s.rate_control).max_bitrate), "{l:?}");
                    if s.rate_control == RateControl::Lossless {
                        assert_eq!((l.ssim, l.worst), (1.0, 1.0));
                    }
                    assert!(!s.preset.contains("such") && s.custom.is_empty());
                }
                Err(e) => assert!(!e.is_empty() && e != "stopped" && !(s.encoder == VideoEncoderKind::X264 && s.preset == "veryfast" && s.custom.is_empty()), "{e}"),
            }
        }
        // The first result is enough: the rest is called off.
        let g = Gallery::new((480, 270), 30).unwrap();
        let x264 = |crf| EncoderSettings { target_quality: crf, ..EncoderSettings::defaults(VideoEncoderKind::X264) };
        let list: Vec<EncoderSettings> = (20..40).map(x264).collect();
        let some = g.look_at_all(&list, |_, _| false);
        assert!(some[0].is_ok() && some[19] == Err("stopped".into()));
        assert!(Gallery::new((2, 2), 60).is_err());
    }
}
