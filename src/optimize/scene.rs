//! The mini game of the optimizer: a full-screen window in a process of its own, so that it competes with
//! the recorder for the graphics card like a real game. It plays itself, always the same way, and times
//! every frame.
//!
//! It never waits for the monitor: each frame is drawn as soon as the last one is done, and shown if the
//! monitor can take it. So neither a fixed refresh rate, nor G-SYNC or FreeSync, nor V-Sync forced in the
//! driver changes the figures. A frame rate limiter, which would hold up `Present`, is noticed and
//! avoided by showing frames a little less often than it allows.
//!
//! It takes orders on stdin, one per line, and answers on stdout. When stdin closes, whoever started
//! it is gone, and it goes too.

use crate::capture::{fail, monitor_rect};
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};
use windows::core::{s, w, Interface, Result, BOOL, PCSTR};
use windows::Win32::Foundation::{HANDLE, HMODULE, HWND, LPARAM, LRESULT, RECT, WAIT_OBJECT_0, WPARAM};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::*;

const HLSL: &str = include_str!("scene.hlsl");

/// What the other side can ask for.
#[derive(Clone, PartialEq, Debug)]
pub enum Order {
    /// Make the scene heavy enough to run at about this many fps. Answer: `Calibrated`.
    Calibrate(f64),
    /// Become slower, down to so many fps, until `Back`. Answer: `Calibrated`.
    Slower(f64),
    /// As fast as before `Slower`.
    Back,
    /// Hardly draw anything until the next `Start` or `Text`, so that something else can be measured.
    Rest,
    /// Go back to the beginning behind a short fade to black. Takes `FADE`, before the timing begins.
    Fade,
    /// Show this text.
    Text(String),
    /// Play from the beginning and start timing.
    Start,
    /// How did it run since `Start`? Answer: `Frames`. The timing goes on.
    Read,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Answer {
    Ready,
    /// `cap`: something limits how many frames per second can be shown.
    Calibrated { fps: f64, cap: Option<f64> },
    Frames(Frames),
    /// Escape was pressed.
    Cancelled,
    Failed(String),
}

/// Every frame since `Start`. What they mean is worked out by the other side, where it holds up no frame.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Frames {
    /// Milliseconds from each to the next.
    pub ms: Vec<f32>,
    /// Frames per second that went to the monitor.
    pub shown: f64,
    /// Another window came to the front meanwhile.
    pub disturbed: bool,
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Timing {
    pub fps: f64,
    /// Average of the slowest 1 %, as fps; see `low`.
    pub low: f64,
    /// Average of the slowest 0.1 %, as fps. None with too few frames to have any.
    pub low01: Option<f64>,
    pub stutters: u32,
    /// How far chance alone may move `fps` and `low`: their standard errors, in percent.
    pub fps_error: f64,
    pub low_error: f64,
    /// All frames together.
    pub seconds: f64,
}

impl Order {
    pub fn line(&self) -> String {
        match self {
            Order::Calibrate(fps) => format!("calibrate {fps}"),
            Order::Slower(fps) => format!("slower {fps}"),
            Order::Back => "back".into(),
            Order::Rest => "rest".into(),
            Order::Fade => "fade".into(),
            Order::Text(t) => format!("text {}", t.replace('\n', "\\n")),
            Order::Start => "start".into(),
            Order::Read => "read".into(),
        }
    }

    fn parse(line: &str) -> Option<Order> {
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        Some(match word {
            "calibrate" => Order::Calibrate(rest.parse().ok()?),
            "slower" => Order::Slower(rest.parse().ok()?),
            "back" => Order::Back,
            "rest" => Order::Rest,
            "fade" => Order::Fade,
            "text" => Order::Text(rest.replace("\\n", "\n")),
            "start" => Order::Start,
            "read" => Order::Read,
            _ => return None,
        })
    }
}

impl Answer {
    fn line(&self) -> String {
        match self {
            Answer::Ready => "ready".into(),
            Answer::Calibrated { fps, cap } => format!("calibrated {fps} {}", cap.unwrap_or(0.0)),
            Answer::Frames(f) => {
                let mut line = format!("frames {} {}", f.shown, f.disturbed);
                for ms in &f.ms {
                    line += &format!(" {ms:.3}");
                }
                line
            }
            Answer::Cancelled => "cancelled".into(),
            Answer::Failed(e) => format!("failed {}", e.replace('\n', " ")),
        }
    }

    pub fn parse(line: &str) -> Option<Answer> {
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        let mut parts = rest.split(' ');
        Some(match word {
            "ready" => Answer::Ready,
            "calibrated" => Answer::Calibrated { fps: parts.next()?.parse().ok()?, cap: Some(parts.next()?.parse().ok()?).filter(|&c| c > 0.0) },
            "frames" => Answer::Frames(Frames {
                shown: parts.next()?.parse().ok()?,
                disturbed: parts.next()?.parse().ok()?,
                ms: parts.map(|p| p.parse().ok()).collect::<Option<_>>()?,
            }),
            "cancelled" => Answer::Cancelled,
            "failed" => Answer::Failed(rest.into()),
            _ => return None,
        })
    }
}

fn answer(a: Answer) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{}", a.line());
    let _ = out.flush();
}

/// `monitor` is the number from the settings.
pub fn run(monitor: u32) {
    let (tx, orders) = channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(|l| l.ok()) {
            if let Some(o) = Order::parse(&line) {
                let _ = tx.send(o);
            }
        }
        std::process::exit(0);
    });
    if let Err(e) = play(monitor, orders) {
        answer(Answer::Failed(e.message()));
    }
}

/// How the frames came out; `ms` is the time from each to the next.
pub fn timing(ms: &[f32]) -> Timing {
    if ms.len() < 10 {
        return Timing::default();
    }
    let all = ms.iter().map(|&x| x as f64).sum::<f64>();
    Timing {
        fps: 1000.0 / (all / ms.len() as f64).max(0.001),
        low: low(ms),
        // With fewer than that, a tenth of a percent isn't even one frame.
        low01: (ms.len() >= 1000).then(|| 1000.0 / slowest(&mut ms.to_vec(), 0.001).max(0.001)),
        stutters: stutters(ms),
        fps_error: fps_error(ms),
        low_error: low_error(ms),
        seconds: all / 1000.0,
    }
}

/// Average of the slowest frames, `share` of them all but at least one, in ms. The last one counts in part: with
/// whole frames only, 201 of them would be judged by three and 199 by two. Changes the order.
fn slowest(ms: &mut [f32], share: f64) -> f64 {
    let n = (ms.len() as f64 * share).clamp(1.0, ms.len() as f64);
    let whole = n as usize;
    if whole < ms.len() {
        ms.select_nth_unstable_by(whole, |a, b| b.total_cmp(a));
    }
    let part = ms.get(whole).map_or(0.0, |&x| x as f64 * (n - whole as f64));
    (ms[..whole].iter().map(|&x| x as f64).sum::<f64>() + part) / n
}

/// Average of the slowest 1 %, as fps. Taken every second (every two in a long test), and the middle one counts: a
/// single hiccup, of whatever program, must not decide, but stutter that keeps coming back does.
fn low(ms: &[f32]) -> f64 {
    let seconds = ms.iter().map(|&x| x as f64).sum::<f64>() / 1000.0;
    let parts = ((seconds / if seconds < 20.0 { 1.0 } else { 2.0 }).round() as usize).clamp(1, ms.len());
    let mut slow: Vec<f64> = ms.chunks(ms.len().div_ceil(parts)).map(|part| slowest(&mut part.to_vec(), 0.01)).collect();
    slow.sort_by(f64::total_cmp);
    // The middle of an even number lies between two. Always taking the slower one would make short tests look worse.
    let n = slow.len();
    1000.0 / ((slow[(n - 1) / 2] + slow[n / 2]) / 2.0).max(0.001)
}

/// Frames that took much longer than the ones around them. Compared with their neighbours, a game that is slow for a
/// while doesn't stutter, and the same rule works at 60 and at 300 fps.
fn stutters(ms: &[f32]) -> u32 {
    /// Frames to compare with, half of them before and half after.
    const AROUND: usize = 61;
    /// So many times as long as the middle one: the picture visibly stands still.
    const LONG: f32 = 2.5;
    /// Where frame times jump about anyway, or can't be measured any better, a frame has to stand out from that too: by so
    /// many times the usual distance from the middle.
    const STANDS_OUT: f32 = 12.0;
    let middle = |v: &mut Vec<f32>| {
        let half = v.len() / 2;
        *v.select_nth_unstable_by(half, f32::total_cmp).1
    };
    let mut near = Vec::with_capacity(AROUND);
    let is_long = |i: &usize| {
        let first = i.saturating_sub(AROUND / 2).min(ms.len().saturating_sub(AROUND));
        near.clear();
        near.extend(&ms[first..ms.len().min(first + AROUND)]);
        let usual = middle(&mut near);
        if ms[*i] <= usual * LONG {
            return false;
        }
        near.iter_mut().for_each(|x| *x = (*x - usual).abs());
        ms[*i] > usual + middle(&mut near) * STANDS_OUT
    };
    (0..ms.len()).filter(is_long).count() as u32
}

/// Standard error of the average frame time (and so of the fps), in percent. A slow frame is usually followed by another
/// one, so counting each as a measurement of its own would promise far too much. Averages of longer blocks are nearly
/// independent. How long is long enough differs, so the most careful of several lengths counts.
fn fps_error(ms: &[f32]) -> f64 {
    let error = |blocks: usize| {
        let means: Vec<f64> = ms.chunks_exact(ms.len() / blocks).take(blocks).map(|c| c.iter().map(|&x| x as f64).sum::<f64>() / c.len() as f64).collect();
        let (mean, spread) = mean_and_spread(&means);
        spread / (blocks as f64).sqrt() / mean.max(0.001) * 100.0
    };
    [8, 16, 32].into_iter().filter(|b| ms.len() >= b * 4).map(error).fold(0.0, f64::max)
}

fn mean_and_spread(v: &[f64]) -> (f64, f64) {
    let mean = v.iter().sum::<f64>() / v.len() as f64;
    (mean, (v.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (v.len() as f64 - 1.0).max(1.0)).sqrt())
}

/// The same for `low`, for which there is no formula: how much does it change when the test is put together anew from
/// blocks of its own, drawn at random? (A block bootstrap.) The same frames always give the same answer.
fn low_error(ms: &[f32]) -> f64 {
    const ROUNDS: usize = 200;
    let seconds = ms.iter().map(|&x| x as f64).sum::<f64>() / 1000.0;
    // A quarter of a second each: longer than slow frames stick together, and there are still enough of them.
    let blocks = ((seconds * 4.0) as usize).clamp(8, 64);
    if ms.len() < blocks * 4 {
        return 0.0;
    }
    let size = ms.len() / blocks;
    let mut random = 0x9E37_79B9_7F4A_7C15u64;
    let mut anew = Vec::with_capacity(size * blocks);
    let lows: Vec<f64> = (0..ROUNDS)
        .map(|_| {
            anew.clear();
            for _ in 0..blocks {
                // (xorshift)
                random ^= random << 13;
                random ^= random >> 7;
                random ^= random << 17;
                let at = (random >> 32) as usize % blocks * size;
                anew.extend_from_slice(&ms[at..at + size]);
            }
            low(&anew)
        })
        .collect();
    let (mean, spread) = mean_and_spread(&lows);
    spread / mean.max(0.001) * 100.0
}

/// Threads that do a fixed amount of work for every frame, like a game's physics and AI. A recorder
/// that takes too much of the processor makes them, and so the frame, late.
struct Workers {
    begin: Arc<Barrier>,
    end: Arc<Barrier>,
    /// Rounds of work per frame.
    rounds: Arc<AtomicU64>,
    per_ms: f64,
}

fn work(rounds: u64) -> f32 {
    (0..rounds).fold(1.0f32, |x, i| std::hint::black_box((x + i as f32).sqrt() + 0.5))
}

impl Workers {
    fn new() -> Workers {
        let count = std::thread::available_parallelism().map_or(4, |n| n.get()).div_ceil(2).clamp(1, 6);
        let (begin, end) = (Arc::new(Barrier::new(count + 1)), Arc::new(Barrier::new(count + 1)));
        let rounds = Arc::new(AtomicU64::new(0));
        for _ in 0..count {
            let (begin, end, rounds) = (begin.clone(), end.clone(), rounds.clone());
            std::thread::spawn(move || loop {
                begin.wait();
                std::hint::black_box(work(rounds.load(Ordering::Relaxed)));
                end.wait();
            });
        }
        const TEST: u64 = 2_000_000;
        work(TEST);
        let t = Instant::now();
        work(TEST);
        Workers { begin, end, rounds, per_ms: TEST as f64 / (t.elapsed().as_secs_f64() * 1000.0).max(0.01) }
    }

    fn set_ms(&self, ms: f64) {
        self.rounds.store((ms * self.per_ms) as u64, Ordering::Relaxed);
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Constants {
    size: [f32; 2],
    time: f32,
    load: u32,
    text: [f32; 4],
    /// The fps display: left, top, width of a digit, height.
    meter: [f32; 4],
    fps: u32,
    /// In the texture with the digits: where the first one begins, and the width of it all.
    inset: f32,
    strip: f32,
    /// 1 = black, except for text.
    dark: f32,
    /// 1 = shows the pause symbol.
    paused: f32,
    unused: [f32; 3],
}

/// Development aid: debug builds started with LUXREPLAY_PRETEND=vsync, or =60, behave as if the driver forced
/// V-Sync or a limiter allowed 60 fps.
enum Pretend {
    VSync,
    /// Time between frames, and when the next one is allowed.
    Limit(Duration, Instant),
}

fn pretend() -> Option<Pretend> {
    let wish = std::env::var("LUXREPLAY_PRETEND").ok().filter(|_| cfg!(debug_assertions))?;
    if wish == "vsync" { Some(Pretend::VSync) } else { wish.parse().ok().map(|fps: f64| Pretend::Limit(Duration::from_secs_f64(1.0 / fps), Instant::now())) }
}

struct Stage {
    hwnd: HWND,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    swap: IDXGISwapChain1,
    target: ID3D11RenderTargetView,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    constants: ID3D11Buffer,
    words: Option<ID3D11ShaderResourceView>,
    digits: ID3D11ShaderResourceView,
    /// Tells when the graphics card is done with a frame.
    fence: ID3D11Fence,
    done: HANDLE,
    count: u64,
    /// Set while the monitor can take another frame.
    ready: HANDLE,
    workers: Workers,
    now: Constants,
    tearing: bool,
    began: Instant,
    /// Where the scene was then, and whether it runs forwards (1) or backwards (-1).
    from: (f32, f32),
    last: Instant,
    paused: bool,
    frames: Vec<f32>,
    shown: u32,
    last_shown: Instant,
    /// Frames are shown no more often than this.
    show_every: Duration,
    pretend: Option<Pretend>,
    /// Spent in `Present`.
    blocked: Duration,
    /// For the fps display: since when, and how many frames.
    counted: (Instant, u32),
    was_in_front: bool,
    disturbed: bool,
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_SETCURSOR => {
            SetCursor(None);
            LRESULT(1)
        }
        WM_CLOSE => LRESULT(0), // Escape ends it, and tells the other side
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// The graphics card a game would use: the fastest one.
pub(super) fn adapter() -> Result<IDXGIAdapter1> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        if let Ok(f) = factory.cast::<IDXGIFactory6>() {
            if let Ok(a) = f.EnumAdapterByGpuPreference(0, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE) {
                return Ok(a);
            }
        }
        factory.EnumAdapters1(0)
    }
}

/// Device, shaders and the buffer for `Constants`; no window needed.
fn graphics() -> Result<(ID3D11Device, ID3D11DeviceContext, ID3D11VertexShader, ID3D11PixelShader, ID3D11Buffer)> {
    let compile = |entry: PCSTR, profile: PCSTR| crate::capture::compile(HLSL, entry, profile).map_err(|e| fail(&e));
    unsafe {
        let (mut device, mut context) = (None, None);
        D3D11CreateDevice(
            &adapter()?,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&[D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
        let device: ID3D11Device = device.ok_or_else(|| fail("no D3D11 device"))?;
        let context = context.ok_or_else(|| fail("no D3D11 context"))?;
        let (mut vs, mut ps, mut constants) = (None, None, None);
        device.CreateVertexShader(&compile(s!("vs_main"), s!("vs_5_0"))?, None, Some(&mut vs))?;
        device.CreatePixelShader(&compile(s!("ps_main"), s!("ps_5_0"))?, None, Some(&mut ps))?;
        let desc = D3D11_BUFFER_DESC {
            ByteWidth: std::mem::size_of::<Constants>() as u32,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };
        device.CreateBuffer(&desc, None, Some(&mut constants))?;
        let missing = || fail("a shader is missing");
        Ok((device, context, vs.ok_or_else(missing)?, ps.ok_or_else(missing)?, constants.ok_or_else(missing)?))
    }
}

fn target_view(device: &ID3D11Device, texture: &ID3D11Texture2D) -> Result<ID3D11RenderTargetView> {
    let mut view = None;
    unsafe { device.CreateRenderTargetView(texture, None, Some(&mut view))? };
    view.ok_or_else(|| fail("no render target"))
}

/// One frame into the target. `size` in pixels.
fn draw(
    context: &ID3D11DeviceContext,
    target: &ID3D11RenderTargetView,
    shaders: (&ID3D11VertexShader, &ID3D11PixelShader),
    buffer: &ID3D11Buffer,
    c: &Constants,
    words: Option<&ID3D11ShaderResourceView>,
    digits: Option<&ID3D11ShaderResourceView>,
) {
    unsafe {
        context.UpdateSubresource(buffer, 0, None, c as *const _ as *const _, 0, 0);
        context.OMSetRenderTargets(Some(&[Some(target.clone())]), None);
        context.RSSetViewports(Some(&[D3D11_VIEWPORT { Width: c.size[0], Height: c.size[1], MaxDepth: 1.0, ..Default::default() }]));
        context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        context.VSSetShader(shaders.0, None);
        context.PSSetShader(shaders.1, None);
        context.PSSetConstantBuffers(0, Some(&[Some(buffer.clone())]));
        context.PSSetShaderResources(0, Some(&[words.cloned(), digits.cloned()]));
        context.Draw(3, 0);
    }
}

/// A line of text, its size, and how bright it is.
type Line<'a> = (&'a str, i32, u8);

/// White text on black, as a texture. The lines are centered, with `space` around them (left and right, above and below).
/// Drawn `FINE` times as large and then reduced: Windows' own small letters look jagged.
fn words(device: &ID3D11Device, lines: &[Line], space: (i32, i32)) -> Result<(ID3D11ShaderResourceView, [f32; 2])> {
    const FINE: i32 = 4;
    unsafe {
        let dc = CreateCompatibleDC(None);
        let old_font = GetCurrentObject(dc, OBJ_FONT);
        let mut lines: Vec<_> = lines
            .iter()
            .map(|&(text, size, bright)| {
                let font = CreateFontW(
                    -size * FINE, 0, 0, 0, if bright == 255 { FW_SEMIBOLD } else { FW_NORMAL }.0 as i32, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0,
                    w!("Segoe UI"),
                );
                SelectObject(dc, font.into());
                let mut wide: Vec<u16> = text.encode_utf16().collect();
                let mut rect = RECT::default();
                DrawTextW(dc, &mut wide, &mut rect, DT_CALCRECT | DT_NOPREFIX | DT_SINGLELINE);
                (wide, font, rect, bright as u32 * 0x010101)
            })
            .collect();
        let width = lines.iter().map(|l| l.2.right).max().unwrap_or(0) / FINE + 1 + 2 * space.0;
        let gap = space.1 / 3;
        let height = lines.iter().map(|l| l.2.bottom).sum::<i32>() / FINE + 1 + 2 * space.1 + gap * (lines.len() as i32 - 1);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width * FINE,
                biHeight: -height * FINE, // top row first
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let made = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0);
        let view = made.and_then(|bitmap| {
            let old = SelectObject(dc, bitmap.into());
            SetBkMode(dc, TRANSPARENT);
            let mut top = space.1 * FINE;
            for (wide, font, rect, color) in &mut lines {
                SelectObject(dc, (*font).into());
                SetTextColor(dc, windows::Win32::Foundation::COLORREF(*color));
                let mut place = RECT { left: 0, top, right: width * FINE, bottom: top + rect.bottom };
                DrawTextW(dc, wide, &mut place, DT_NOPREFIX | DT_SINGLELINE | DT_CENTER);
                top += rect.bottom + gap * FINE;
            }
            let _ = GdiFlush();
            let (w, fine) = (width as usize, FINE as usize);
            let large = std::slice::from_raw_parts(bits as *const [u8; 4], w * height as usize * fine * fine);
            let mut small = vec![0u32; w * height as usize];
            for (i, p) in large.iter().enumerate() {
                small[i / (w * fine) / fine * w + i % (w * fine) / fine] += p[1] as u32;
            }
            small.iter_mut().for_each(|p| *p = *p / (fine * fine) as u32 * 0x010101);
            let desc = D3D11_TEXTURE2D_DESC {
                Width: width as u32,
                Height: height as u32,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_IMMUTABLE,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                ..Default::default()
            };
            let data = D3D11_SUBRESOURCE_DATA { pSysMem: small.as_ptr() as *const _, SysMemPitch: width as u32 * 4, SysMemSlicePitch: 0 };
            let (mut texture, mut view) = (None, None);
            let made = device
                .CreateTexture2D(&desc, Some(&data), Some(&mut texture))
                .and_then(|_| device.CreateShaderResourceView(texture.as_ref().unwrap(), None, Some(&mut view)));
            SelectObject(dc, old);
            let _ = DeleteObject(bitmap.into());
            made.and_then(|_| view.ok_or_else(|| fail("no text")))
        });
        SelectObject(dc, old_font);
        for (_, font, ..) in lines {
            let _ = DeleteObject(font.into());
        }
        let _ = DeleteDC(dc);
        Ok((view?, [width as f32, height as f32]))
    }
}

/// What is going on, on a small panel: the first line and those after the second are less important.
fn message(device: &ID3D11Device, text: &str, screen_height: f32) -> Result<(ID3D11ShaderResourceView, [f32; 2])> {
    let h = screen_height as i32;
    let (big, small) = ((h / 52).max(14), (h / 68).max(12));
    let lines: Vec<Line> = text.lines().enumerate().map(|(i, l)| if i == 1 { (l, big, 255) } else { (l, small, 175) }).collect();
    words(device, &lines, (big * 5 / 4, big * 3 / 4))
}

/// The digits for the fps display, and the constants that say where it is.
fn fps_display(device: &ID3D11Device, c: &mut Constants) -> Result<ID3D11ShaderResourceView> {
    let size = (c.size[1] as i32 / 34).max(20);
    let space = (size * 2 / 3, size / 4);
    let (_, [ten, _]) = words(device, &[("0123456789", size, 255)], space)?;
    let (view, [strip, height]) = words(device, &[("0123456789 FPS", size, 255)], space)?;
    let digit = (ten - 2.0 * space.0 as f32) / 10.0; // all are equally wide
    c.meter = [(c.size[0] * 0.02).round() + space.0 as f32, (c.size[1] * 0.035).round(), digit, height];
    c.inset = space.0 as f32;
    c.strip = strip;
    Ok(view)
}

/// Pictures of the scene at these times, in the encoders' own format (NV12). Drawn without a window.
pub fn pictures((width, height): (u32, u32), times: &[f32]) -> Result<Vec<Vec<u8>>> {
    let (device, context, vs, ps, buffer) = graphics()?;
    let texture = |usage, bind: i32, access: i32| {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: usage,
            BindFlags: bind as u32,
            CPUAccessFlags: access as u32,
            MiscFlags: 0,
        };
        let mut t = None;
        unsafe { device.CreateTexture2D(&desc, None, Some(&mut t)) }.and_then(|_| t.ok_or_else(|| fail("no texture")))
    };
    let picture = texture(D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET.0, 0)?;
    let copy = texture(D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0)?;
    let target = target_view(&device, &picture)?;
    let mut all = Vec::with_capacity(times.len());
    for &time in times {
        let c = Constants { size: [width as f32, height as f32], time, ..Constants::default() };
        draw(&context, &target, (&vs, &ps), &buffer, &c, None, None);
        unsafe {
            context.CopyResource(&copy, &picture);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let bytes = std::slice::from_raw_parts(map.pData as *const u8, map.RowPitch as usize * height as usize);
            all.push(nv12(bytes, map.RowPitch as usize, width as usize, height as usize));
            context.Unmap(&copy, 0);
        }
    }
    Ok(all)
}

/// BGRA to NV12, BT.709 with limited range. Width and height are even.
fn nv12(bgra: &[u8], pitch: usize, width: usize, height: usize) -> Vec<u8> {
    let mut out = vec![0u8; width * height * 3 / 2];
    let (luma, chroma) = out.split_at_mut(width * height);
    for (y, row) in luma.chunks_exact_mut(width).enumerate() {
        for (p, to) in bgra[y * pitch..].chunks_exact(4).zip(row) {
            let (b, g, r) = (p[0] as i32, p[1] as i32, p[2] as i32);
            *to = ((47 * r + 157 * g + 16 * b + 128) / 256 + 16) as u8;
        }
    }
    for (y, row) in chroma.chunks_exact_mut(width).enumerate() {
        for (p, to) in bgra[2 * y * pitch..].chunks_exact(8).zip(row.chunks_exact_mut(2)) {
            let (b, g, r) = (p[0] as i32, p[1] as i32, p[2] as i32);
            to[0] = ((-26 * r - 86 * g + 112 * b + 128) / 256 + 128) as u8;
            to[1] = ((112 * r - 102 * g - 10 * b + 128) / 256 + 128) as u8;
        }
    }
    out
}

impl Stage {
    fn new(monitor: u32) -> Result<Stage> {
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED);
            let (x, y, width, height) = monitor_rect(monitor).ok_or_else(|| fail("no monitor found"))?;
            let hinst = GetModuleHandleW(None)?;
            let class = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: hinst.into(), lpszClassName: w!("LuxReplayScene"), ..Default::default() };
            RegisterClassW(&class);
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST,
                class.lpszClassName,
                w!("LuxReplay - Optimize"),
                WS_POPUP,
                x,
                y,
                width as i32,
                height as i32,
                None,
                None,
                Some(hinst.into()),
                None,
            )?;
            let (device, context, vs, ps, constants) = graphics()?;
            let dxgi: IDXGIDevice1 = device.cast()?;
            let factory: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;
            let mut tearing = BOOL(0);
            if let Ok(f) = factory.cast::<IDXGIFactory5>() {
                let _ = f.CheckFeatureSupport(DXGI_FEATURE_PRESENT_ALLOW_TEARING, &mut tearing as *mut _ as *mut _, 4);
            }
            let tearing = tearing.as_bool();
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: width,
                Height: height,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 3,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                Flags: (DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 | if tearing { DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0 } else { 0 }) as u32,
                ..Default::default()
            };
            let swap = factory.CreateSwapChainForHwnd(&device, hwnd, &desc, None, None)?;
            let waitable: IDXGISwapChain2 = swap.cast()?;
            waitable.SetMaximumFrameLatency(2)?;
            let ready = waitable.GetFrameLatencyWaitableObject();
            let mut fence = None;
            device.cast::<ID3D11Device5>()?.CreateFence(0, D3D11_FENCE_FLAG_NONE, &mut fence)?;
            let fence: ID3D11Fence = fence.ok_or_else(|| fail("no fence"))?;
            let done = CreateEventW(None, false, false, None)?;
            let _ = factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);
            let target = target_view(&device, &swap.GetBuffer(0)?)?;
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let size = [width as f32, height as f32];
            let mut now = Constants { size, ..Constants::default() };
            let digits = fps_display(&device, &mut now)?;
            Ok(Stage {
                hwnd,
                device,
                context,
                swap,
                target,
                vs,
                ps,
                constants,
                words: None,
                digits,
                fence,
                done,
                count: 0,
                ready,
                workers: Workers::new(),
                now,
                tearing,
                began: Instant::now(),
                from: (0.0, 1.0),
                last: Instant::now(),
                paused: false,
                frames: Vec::with_capacity(50_000),
                shown: 0,
                last_shown: Instant::now(),
                show_every: Duration::ZERO,
                pretend: pretend(),
                blocked: Duration::ZERO,
                counted: (Instant::now(), 0),
                was_in_front: false,
                disturbed: false,
            })
        }
    }

    /// False when the user wants out.
    fn frame(&mut self) -> Result<bool> {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            // Works even if Windows refused to give the window the focus.
            if GetAsyncKeyState(VK_ESCAPE.0 as i32) < 0 {
                return Ok(false);
            }
            let in_front = GetForegroundWindow() == self.hwnd;
            self.disturbed |= self.was_in_front && !in_front;

            self.workers.begin.wait();
            // A pause is a still picture: in slow motion it would look like a fault.
            if !self.paused {
                self.now.time = self.from.0 + self.from.1 * self.began.elapsed().as_secs_f32();
            }
            draw(&self.context, &self.target, (&self.vs, &self.ps), &self.constants, &self.now, self.words.as_ref(), Some(&self.digits));
            self.workers.end.wait();
            // As many frames as the PC can do: only then does it show what recording costs. If the
            // monitor isn't ready for this one, the next one takes its place.
            if self.last_shown.elapsed() >= self.show_every && WaitForSingleObject(self.ready, 0) == WAIT_OBJECT_0 {
                let before = Instant::now();
                match self.pretend {
                    Some(Pretend::VSync) => self.swap.Present(1, DXGI_PRESENT(0)),
                    _ => self.swap.Present(0, if self.tearing { DXGI_PRESENT_ALLOW_TEARING } else { DXGI_PRESENT(0) }),
                }
                .ok()?;
                if let Some(Pretend::Limit(every, next)) = &mut self.pretend {
                    std::thread::sleep(next.saturating_duration_since(Instant::now()));
                    *next = Instant::now() + *every;
                }
                self.blocked += before.elapsed();
                self.last_shown = before;
                self.shown += 1;
            }
            self.wait_for_graphics()?;
        }
        let now = Instant::now();
        self.frames.push((now - self.last).as_secs_f32() * 1000.0);
        self.last = now;
        self.counted.1 += 1;
        let since = (now - self.counted.0).as_secs_f32();
        if since >= 0.5 {
            self.now.fps = if self.paused { 0 } else { (self.counted.1 as f32 / since).round() as u32 };
            self.counted = (now, 0);
        }
        Ok(true)
    }

    /// Lets the graphics card be one frame behind, so that it always has something to do.
    fn wait_for_graphics(&mut self) -> Result<()> {
        self.count += 1;
        unsafe {
            let context: ID3D11DeviceContext4 = self.context.cast()?;
            context.Signal(&self.fence, self.count)?;
            context.Flush();
            let before = self.count - 1;
            if self.fence.GetCompletedValue() < before {
                self.fence.SetEventOnCompletion(before, self.done)?;
                if WaitForSingleObject(self.done, 10_000) != WAIT_OBJECT_0 {
                    return Err(fail("the graphics card doesn't respond"));
                }
            }
            self.device.GetDeviceRemovedReason()
        }
    }

    fn timing(&self) -> Frames {
        let seconds = self.began.elapsed().as_secs_f64().max(0.001);
        Frames { ms: self.frames.clone(), shown: self.shown as f64 / seconds, disturbed: self.disturbed }
    }

    /// From the beginning.
    fn start(&mut self) {
        // Something else may have come to the front. If Windows doesn't allow this, the game goes on behind it.
        unsafe {
            if GetForegroundWindow() != self.hwnd {
                let _ = SetForegroundWindow(self.hwnd);
            }
            self.was_in_front = GetForegroundWindow() == self.hwnd;
        }
        self.go_on(0.0, 1.0);
    }

    /// Without it, going back to the beginning looks like a fault. False when the user wants out.
    fn fade(&mut self) -> Result<bool> {
        let half = FADE.as_secs_f32() / 2.0;
        // The second half ends where the scene begins, so that `Start` isn't seen.
        for (from, dark) in [(self.now.time, 0.0), (-half, 1.0)] {
            self.go_on(from, 1.0);
            while self.began.elapsed() < FADE / 2 {
                self.now.dark = (dark - self.began.elapsed().as_secs_f32() / half).abs().min(1.0);
                if !self.frame()? {
                    return Ok(false);
                }
            }
        }
        self.now.dark = 0.0;
        Ok(true)
    }

    /// Starts timing without a jump in the picture, if `from` is where the scene is now.
    fn go_on(&mut self, from: f32, direction: f32) {
        self.from = (from, direction);
        self.began = Instant::now();
        self.last = self.began;
        self.frames.clear();
        self.shown = 0;
        self.blocked = Duration::ZERO;
        self.disturbed = false;
    }

    /// None when the user wants out.
    fn run_for(&mut self, time: Duration) -> Result<Option<f64>> {
        self.run_on(time, 1.0)
    }

    fn run_on(&mut self, time: Duration, direction: f32) -> Result<Option<f64>> {
        self.go_on(self.now.time, direction);
        while self.began.elapsed() < time {
            if !self.frame()? {
                return Ok(None);
            }
        }
        Ok(Some(self.frames.len() as f64 * 1000.0 / self.frames.iter().sum::<f32>().max(0.001) as f64))
    }

    /// Does a frame rate limiter (in the driver, RTSS, ...) hold up `Present`? Then stay below it. With the
    /// scene at its lightest. The outer None when the user wants out.
    fn find_cap(&mut self) -> Result<Option<Option<f64>>> {
        self.show_every = Duration::ZERO;
        if self.run_for(Duration::from_millis(1000))?.is_none() {
            return Ok(None);
        }
        let cap = capped(self.began.elapsed(), self.blocked, self.shown);
        if let Some(cap) = cap {
            self.show_every = Duration::from_secs_f64(1.0 / (cap * 0.9));
        }
        Ok(Some(cap))
    }

    /// Find the extra work that brings the scene to `fps`.
    fn calibrate(&mut self, fps: f64) -> Result<Option<f64>> {
        // Graphics cards need a moment under load to reach their normal clock speed.
        let Some(mut now) = self.run_for(Duration::from_millis(1500))? else { return Ok(None) };
        let mut before = (0.0, 1000.0 / now.max(1.0));
        let mut direction = 1.0;
        for round in 0..14 {
            if (now / fps - 1.0).abs() < 0.04 || (self.now.load == 0 && now < fps) {
                break;
            }
            let (load, ms) = (self.now.load as f64, 1000.0 / now.max(1.0));
            let per_round = (ms - before.1) / (load - before.0);
            let want = if round == 0 || !per_round.is_finite() || per_round <= 0.0 { load * 4.0 + 8.0 } else { load + (1000.0 / fps - ms) / per_round };
            before = (load, ms);
            // Carefully upwards: a guess that is far too high could freeze a slow graphics card.
            self.now.load = want.clamp(load / 4.0, load * 4.0 + 8.0).clamp(0.0, 100_000.0).round() as u32;
            // The same stretch forwards and backwards: it makes the tries comparable, and nothing jumps.
            let Some(v) = self.run_on(Duration::from_millis(700), direction)? else { return Ok(None) };
            now = v;
            direction = -direction;
        }
        Ok(Some(now))
    }

    fn show(&mut self, text: &str) -> Result<()> {
        let (view, [width, height]) = message(&self.device, text, self.now.size[1])?;
        self.words = Some(view);
        self.now.text = [((self.now.size[0] - width) / 2.0).round(), (self.now.size[1] * 0.035).round(), width, height];
        Ok(())
    }
}

/// The frames per second a limiter allows, if one is at work. `Present` normally takes a fraction of a
/// millisecond; a limiter makes it sleep for much of the frame.
fn capped(time: Duration, blocked: Duration, shown: u32) -> Option<f64> {
    let each = blocked.as_secs_f64() * 1000.0 / shown.max(1) as f64;
    (each > 1.0 && blocked.as_secs_f64() > time.as_secs_f64() * 0.25).then(|| shown as f64 / time.as_secs_f64())
}

/// How long `Order::Fade` takes.
pub const FADE: Duration = Duration::from_millis(600);

fn play(monitor: u32, orders: Receiver<Order>) -> Result<()> {
    let mut stage = Stage::new(monitor)?;
    answer(Answer::Ready);
    // The work of the graphics card and, in ms, the processor.
    let (mut normal, mut slowed, mut resting) = ((0, 0.0), false, false);
    loop {
        while let Ok(order) = orders.try_recv() {
            // (A new text doesn't end the pause.)
            resting = order == Order::Rest || (resting && matches!(order, Order::Text(_)));
            if stage.paused && !resting {
                stage.go_on(stage.now.time, 1.0); // from where it stopped
            }
            stage.paused = resting;
            stage.now.paused = resting as u8 as f32;
            if resting {
                stage.now.fps = 0;
            }
            match order {
                Order::Text(t) => stage.show(&t)?,
                Order::Start => stage.start(),
                Order::Fade => {
                    if !stage.fade()? {
                        return cancelled();
                    }
                }
                Order::Read => {
                    // Writing thousands of numbers would hold up the next frame, and the timing may go on.
                    let frames = stage.timing();
                    std::thread::spawn(move || answer(Answer::Frames(frames)));
                }
                Order::Calibrate(fps) => {
                    stage.now.load = 0;
                    let ms = 1000.0 / fps * 0.45;
                    stage.workers.set_ms(ms);
                    let Some(cap) = stage.find_cap()? else { return cancelled() };
                    let Some(fps) = stage.calibrate(fps)? else { return cancelled() };
                    normal = (stage.now.load, ms);
                    answer(Answer::Calibrated { fps, cap });
                }
                Order::Slower(fps) => {
                    slowed = true;
                    stage.workers.set_ms(1000.0 / fps * 0.45);
                    let Some(fps) = stage.calibrate(fps)? else { return cancelled() };
                    answer(Answer::Calibrated { fps, cap: None });
                }
                Order::Back if slowed => {
                    (stage.now.load, slowed) = (normal.0, false);
                    stage.workers.set_ms(normal.1);
                }
                Order::Back | Order::Rest => {}
            }
        }
        if resting {
            for _ in 0..10 {
                std::thread::sleep(Duration::from_millis(10));
                if unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) } < 0 {
                    return cancelled();
                }
            }
        }
        if !stage.frame()? {
            return cancelled();
        }
    }
}

fn cancelled() -> Result<()> {
    answer(Answer::Cancelled);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_and_answers_survive_the_trip() {
        for o in [Order::Calibrate(144.5), Order::Slower(132.0), Order::Back, Order::Rest, Order::Fade, Order::Text("two\nlines, 60 fps".into()), Order::Start, Order::Read] {
            assert_eq!(Order::parse(&o.line()), Some(o));
        }
        let f = Frames { ms: vec![4.125, 90.5, 3.75], shown: 59.5, disturbed: true };
        for a in [Answer::Ready, Answer::Calibrated { fps: 1.5, cap: None }, Answer::Calibrated { fps: 1.5, cap: Some(60.0) }, Answer::Frames(f), Answer::Frames(Frames::default()), Answer::Cancelled, Answer::Failed("no luck".into())] {
            assert_eq!(Answer::parse(&a.line()), Some(a));
        }
        assert_eq!(Order::parse("nonsense"), None);
    }

    #[test]
    fn slow_frames_show_up_in_the_low_and_as_stutters() {
        let mut ms = vec![5.0f32; 990];
        assert_eq!(timing(&ms).stutters, 0);
        assert!((timing(&ms).low - 200.0).abs() < 0.1);
        ms.extend([50.0; 10]);
        let t = timing(&ms);
        assert_eq!(t.stutters, 10);
        assert!((t.low - 200.0).abs() < 0.1 && (t.fps - 183.5).abs() < 1.0, "all within half a second, so it is a single event: {t:?}");
        assert!((t.low01.unwrap() - 20.0).abs() < 0.1 && (t.seconds - 5.45).abs() < 0.01, "{t:?}");
        assert_eq!(timing(&vec![5.0; 999]).low01, None, "too few frames");
        // A slow frame every half second.
        let often: Vec<f32> = (0..1200).map(|i| if i % 100 == 50 { 30.0 } else { 5.0 }).collect();
        let t = timing(&often);
        assert!(t.stutters == 12 && (t.low - 1000.0 / 30.0).abs() < 0.5, "{t:?}");
        assert_eq!(timing(&[]), Timing::default());
        let mut once = vec![5.0f32; 1200];
        once[100] = 90.0;
        let t = timing(&once);
        assert!(t.stutters == 1 && (t.low - 200.0).abs() < 0.1, "a single hiccup is counted, but doesn't spoil the low: {t:?}");
    }

    /// Frame times around `mean` that change slowly, like those of a game: each is close to the one before.
    fn like_a_game(count: usize, mean: f64, seed: u64) -> Vec<f32> {
        let mut x = seed.wrapping_mul(0x2545_F491_4F6C_DD1D) | 1;
        let mut random = move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 32) as f64 / (1u64 << 32) as f64 - 0.5
        };
        let mut drift = 0.0;
        (0..count + 100)
            .map(|_| {
                drift = drift * 0.9 + random() * 0.05;
                (mean * (1.0 + drift + random() * 0.05)) as f32
            })
            .skip(100)
            .collect()
    }

    #[test]
    fn the_errors_are_as_large_as_repeating_the_test_shows() {
        let tests: Vec<Vec<f32>> = (1..=60).map(|seed| like_a_game(1000, 6.0, seed)).collect();
        let timings: Vec<Timing> = tests.iter().map(|t| timing(t)).collect();
        let really = |f: fn(&Timing) -> f64| {
            let (mean, spread) = mean_and_spread(&timings.iter().map(f).collect::<Vec<_>>());
            spread / mean * 100.0
        };
        let said = |f: fn(&Timing) -> f64| timings.iter().map(f).sum::<f64>() / timings.len() as f64;
        let (fps, low) = ((said(|t| t.fps_error), really(|t| t.fps)), (said(|t| t.low_error), really(|t| t.low)));
        assert!((0.8..1.7).contains(&(fps.0 / fps.1)), "{fps:?}");
        assert!((0.6..1.7).contains(&(low.0 / low.1)), "{low:?}");
        // Taking every frame for a measurement of its own would promise much more.
        let (mean, spread) = mean_and_spread(&tests[0].iter().map(|&x| x as f64).collect::<Vec<_>>());
        assert!(spread / mean * 100.0 / 1000f64.sqrt() < fps.1 * 0.5, "{fps:?}");
        assert_eq!(timings[0], timing(&tests[0]), "the same frames, the same answer");
        // Four times as long, half the error.
        let long = (1..=30).map(|seed| fps_error(&like_a_game(4000, 6.0, seed))).sum::<f64>() / 30.0;
        assert!((0.35..0.7).contains(&(long / fps.0)), "{long} {fps:?}");
    }

    #[test]
    fn stutters_are_the_same_at_any_frame_rate() {
        for fps in [30.0, 60.0, 144.0, 300.0] {
            let mean = 1000.0 / fps;
            let mut ms = like_a_game(1200, mean, 7);
            assert_eq!(stutters(&ms), 0, "{fps} fps");
            for i in [0, 300, 600, 601, 1199] {
                ms[i] = mean as f32 * 3.5;
            }
            assert_eq!(stutters(&ms), 5, "{fps} fps");
            // The game gets heavier for a while. That isn't stutter, but a slow frame meanwhile is.
            ms[200..500].iter_mut().for_each(|x| *x *= 3.0);
            assert!((4..=6).contains(&stutters(&ms)), "{fps} fps: {}", stutters(&ms));
        }
        // Frames that are counted once per millisecond, at 500 fps (see gametest/frames.rs)
        let rough: Vec<f32> = (0..2000).map(|i| [1.0, 3.0, 2.0, 1.0, 5.5, 1.0, 2.0, 3.0][i * 5 % 8]).collect();
        assert_eq!(stutters(&rough), 0, "frame times that can't be measured any better");
    }

    #[test]
    fn the_slowest_frames_are_counted_in_part() {
        assert_eq!(slowest(&mut [1.0, 9.0, 5.0, 1.0], 0.5), 7.0);
        assert_eq!(slowest(&mut [1.0, 9.0, 5.0, 1.0], 0.375), (9.0 + 2.5) / 1.5);
        assert_eq!(slowest(&mut [1.0, 9.0, 5.0, 1.0], 0.01), 9.0);
        assert_eq!(slowest(&mut [2.0], 1.0), 2.0);
    }

    #[test]
    fn a_frame_rate_limiter_is_noticed() {
        let ms = Duration::from_millis;
        assert_eq!(capped(ms(1000), ms(90), 360), None, "a fast PC without one");
        assert_eq!(capped(ms(1000), ms(300), 1500), None, "very many short ones");
        assert_eq!(capped(ms(1000), ms(850), 60), Some(60.0));
        assert_eq!(capped(ms(1000), ms(500), 141), Some(141.0));
        assert_eq!(capped(ms(1000), ms(0), 0), None);
    }

    /// Draws a few frames without a window. With LUXREPLAY_SCENE_DIR set it leaves them there as .bmp files.
    #[test]
    fn the_scene_can_be_drawn() {
        let (device, context, vs, ps, buffer) = graphics().unwrap();
        let (width, height) = (1280u32, 720u32);
        let desc = |usage, bind, access| D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: usage,
            BindFlags: bind,
            CPUAccessFlags: access,
            MiscFlags: 0,
        };
        let texture = |d: D3D11_TEXTURE2D_DESC| {
            let mut t = None;
            unsafe { device.CreateTexture2D(&d, None, Some(&mut t)) }.unwrap();
            t.unwrap()
        };
        let picture = texture(desc(D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET.0 as u32, 0));
        let copy = texture(desc(D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32));
        let target = target_view(&device, &picture).unwrap();
        let (text, [tw, th]) = message(&device, "LuxReplay is testing your PC  \u{b7}  Step 6 of 9 to 19\n1920x1080 at 60 fps, NVIDIA NVENC HEVC, P4 with look-ahead\nNo need to do anything. Press Esc to cancel.", height as f32).unwrap();
        let mut brightness = Vec::new();
        for (i, time) in [0.5f32, 3.0, 3.05, 11.0, 7.0].into_iter().enumerate() {
            let mut c = Constants { size: [width as f32, height as f32], time, load: 4, text: [((width as f32 - tw) / 2.0).round(), 38.0, tw, th], fps: [7, 60, 241, 1358, 0][i], paused: [0.0, 0.0, 0.0, 0.0, 1.0][i], ..Constants::default() };
            let digits = fps_display(&device, &mut c).unwrap();
            draw(&context, &target, (&vs, &ps), &buffer, &c, Some(&text), Some(&digits));
            unsafe {
                context.CopyResource(&copy, &picture);
                let mut map = D3D11_MAPPED_SUBRESOURCE::default();
                context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut map)).unwrap();
                let rows: Vec<u8> = (0..height).rev().flat_map(|y| std::slice::from_raw_parts((map.pData as *const u8).add((y * map.RowPitch) as usize), width as usize * 4).to_vec()).collect();
                context.Unmap(&copy, 0);
                brightness.push(rows.iter().map(|&b| b as u64).sum::<u64>() / rows.len() as u64);
                if let Some(dir) = std::env::var_os("LUXREPLAY_SCENE_DIR") {
                    let mut file = b"BM".to_vec();
                    for v in [54 + rows.len() as u32, 0, 54, 40, width, height, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] {
                        file.extend(v.to_le_bytes());
                    }
                    file.extend(rows);
                    std::fs::write(std::path::Path::new(&dir).join(format!("scene{i}.bmp")), file).unwrap();
                }
            }
        }
        assert!(brightness.iter().all(|b| (65..220).contains(b)), "neither black nor white: {brightness:?}"); // (alpha counts as white)
    }
}
