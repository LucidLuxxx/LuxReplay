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
    /// Show this text.
    Text(String),
    /// Play from the beginning and start timing.
    Start,
    /// How did it run since `Start`? Answer: `Timing`.
    Read,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Answer {
    Ready,
    /// `cap`: something limits how many frames per second can be shown.
    Calibrated { fps: f64, cap: Option<f64> },
    Timing(Timing),
    /// Escape was pressed.
    Cancelled,
    Failed(String),
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Timing {
    pub fps: f64,
    pub low: f64,
    pub stutters: u32,
    /// Frames per second that went to the monitor.
    pub shown: f64,
    /// Another window came to the front meanwhile.
    pub disturbed: bool,
}

impl Order {
    pub fn line(&self) -> String {
        match self {
            Order::Calibrate(fps) => format!("calibrate {fps}"),
            Order::Slower(fps) => format!("slower {fps}"),
            Order::Back => "back".into(),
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
            Answer::Timing(t) => format!("timing {} {} {} {} {}", t.fps, t.low, t.stutters, t.shown, t.disturbed),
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
            "timing" => Answer::Timing(Timing {
                fps: parts.next()?.parse().ok()?,
                low: parts.next()?.parse().ok()?,
                stutters: parts.next()?.parse().ok()?,
                shown: parts.next()?.parse().ok()?,
                disturbed: parts.next()?.parse().ok()?,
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
fn timing(ms: &[f32]) -> Timing {
    if ms.len() < 10 {
        return Timing::default();
    }
    let mut sorted = ms.to_vec();
    sorted.sort_by(|a, b| b.total_cmp(a));
    let average = |v: &[f32]| v.iter().map(|&x| x as f64).sum::<f64>() / v.len() as f64;
    let median = sorted[sorted.len() / 2];
    Timing {
        fps: 1000.0 / average(&sorted).max(0.001),
        low: low(ms),
        stutters: ms.iter().filter(|&&x| x > median * 2.0 + 6.0).count() as u32,
        ..Timing::default()
    }
}

/// Average of the slowest 1 %, as fps. Taken every two seconds, and the middle one counts: a single hiccup,
/// of whatever program, must not decide, but stutter that keeps coming back does.
fn low(ms: &[f32]) -> f64 {
    let seconds = ms.iter().sum::<f32>() / 1000.0;
    let parts = ((seconds / 2.0) as usize).clamp(1, ms.len());
    let mut lows: Vec<f64> = ms
        .chunks(ms.len().div_ceil(parts))
        .map(|part| {
            let mut part = part.to_vec();
            part.sort_by(|a, b| b.total_cmp(a));
            let n = part.len().div_ceil(100);
            1000.0 / (part[..n].iter().map(|&x| x as f64).sum::<f64>() / n as f64).max(0.001)
        })
        .collect();
    lows.sort_by(f64::total_cmp);
    lows[(lows.len() - 1) / 2]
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
    unused: f32,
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
    last: Instant,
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
fn adapter() -> Result<IDXGIAdapter1> {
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

/// White text on black, as a texture.
fn words(device: &ID3D11Device, text: &str, size: i32) -> Result<(ID3D11ShaderResourceView, [f32; 2])> {
    unsafe {
        let dc = CreateCompatibleDC(None);
        let font = CreateFontW(
            -size, 0, 0, 0, FW_SEMIBOLD.0 as i32, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0,
            w!("Segoe UI"),
        );
        let old_font = SelectObject(dc, font.into());
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let mut rect = RECT::default();
        DrawTextW(dc, &mut wide, &mut rect, DT_CALCRECT | DT_NOPREFIX);
        let (width, height) = (rect.right + 2 * size, rect.bottom + size);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // top row first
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
            SetTextColor(dc, windows::Win32::Foundation::COLORREF(0xFFFFFF));
            let mut rect = RECT { left: size, top: size / 2, right: width, bottom: height };
            DrawTextW(dc, &mut wide, &mut rect, DT_NOPREFIX);
            let _ = GdiFlush();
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
            let data = D3D11_SUBRESOURCE_DATA { pSysMem: bits, SysMemPitch: width as u32 * 4, SysMemSlicePitch: 0 };
            let (mut texture, mut view) = (None, None);
            let made = device
                .CreateTexture2D(&desc, Some(&data), Some(&mut texture))
                .and_then(|_| device.CreateShaderResourceView(texture.as_ref().unwrap(), None, Some(&mut view)));
            SelectObject(dc, old);
            let _ = DeleteObject(bitmap.into());
            made.and_then(|_| view.ok_or_else(|| fail("no text")))
        });
        SelectObject(dc, old_font);
        let _ = DeleteObject(font.into());
        let _ = DeleteDC(dc);
        Ok((view?, [width as f32, height as f32]))
    }
}

fn text_size(screen_height: u32) -> i32 {
    (screen_height as i32 / 45).max(14)
}

/// The digits for the fps display, and the constants that say where it is.
fn fps_display(device: &ID3D11Device, c: &mut Constants) -> Result<ID3D11ShaderResourceView> {
    let size = text_size(c.size[1] as u32) * 2;
    let (_, [ten, _]) = words(device, "0123456789", size)?;
    let (view, [strip, height]) = words(device, "0123456789 FPS", size)?;
    let digit = (ten - 2.0 * size as f32) / 10.0; // all are equally wide
    c.meter = [(c.size[0] * 0.03).round() + size as f32, (c.size[1] * 0.04).round(), digit, height];
    c.inset = size as f32;
    c.strip = strip;
    Ok(view)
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
                last: Instant::now(),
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
            self.was_in_front = in_front;

            self.workers.begin.wait();
            self.now.time = self.began.elapsed().as_secs_f32();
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
            self.now.fps = (self.counted.1 as f32 / since).round() as u32;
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

    fn timing(&self) -> Timing {
        let seconds = self.began.elapsed().as_secs_f64().max(0.001);
        Timing { disturbed: self.disturbed, shown: self.shown as f64 / seconds, ..timing(&self.frames) }
    }

    fn start(&mut self) {
        self.began = Instant::now();
        self.last = self.began;
        self.frames.clear();
        self.shown = 0;
        self.blocked = Duration::ZERO;
        self.disturbed = false;
    }

    /// None when the user wants out.
    fn run_for(&mut self, time: Duration) -> Result<Option<f64>> {
        self.start();
        while self.began.elapsed() < time {
            if !self.frame()? {
                return Ok(None);
            }
        }
        Ok(Some(timing(&self.frames).fps))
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
            let Some(v) = self.run_for(Duration::from_millis(700))? else { return Ok(None) };
            now = v;
        }
        Ok(Some(now))
    }

    fn show(&mut self, text: &str) -> Result<()> {
        let (view, [width, height]) = words(&self.device, text, text_size(self.now.size[1] as u32))?;
        self.words = Some(view);
        self.now.text = [((self.now.size[0] - width) / 2.0).round(), (self.now.size[1] * 0.04).round(), width, height];
        Ok(())
    }
}

/// The frames per second a limiter allows, if one is at work. `Present` normally takes a fraction of a
/// millisecond; a limiter makes it sleep for much of the frame.
fn capped(time: Duration, blocked: Duration, shown: u32) -> Option<f64> {
    let each = blocked.as_secs_f64() * 1000.0 / shown.max(1) as f64;
    (each > 1.0 && blocked.as_secs_f64() > time.as_secs_f64() * 0.25).then(|| shown as f64 / time.as_secs_f64())
}

fn play(monitor: u32, orders: Receiver<Order>) -> Result<()> {
    let mut stage = Stage::new(monitor)?;
    answer(Answer::Ready);
    // The work of the graphics card and, in ms, the processor.
    let (mut normal, mut slowed) = ((0, 0.0), false);
    loop {
        while let Ok(order) = orders.try_recv() {
            match order {
                Order::Text(t) => stage.show(&t)?,
                Order::Start => stage.start(),
                Order::Read => answer(Answer::Timing(stage.timing())),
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
                Order::Back => {}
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
        for o in [Order::Calibrate(144.5), Order::Slower(132.0), Order::Back, Order::Text("two\nlines, 60 fps".into()), Order::Start, Order::Read] {
            assert_eq!(Order::parse(&o.line()), Some(o));
        }
        let t = Timing { fps: 99.5, low: 60.25, stutters: 3, shown: 60.0, disturbed: true };
        for a in [Answer::Ready, Answer::Calibrated { fps: 1.5, cap: None }, Answer::Calibrated { fps: 1.5, cap: Some(60.0) }, Answer::Timing(t), Answer::Cancelled, Answer::Failed("no luck".into())] {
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
        assert!((t.low - 20.0).abs() < 0.1 && (t.fps - 183.5).abs() < 1.0, "{t:?}");
        assert_eq!(timing(&[]), Timing::default());
        let mut once = vec![5.0f32; 1200];
        once[100] = 90.0;
        let t = timing(&once);
        assert!(t.stutters == 1 && (t.low - 200.0).abs() < 0.1, "a single hiccup is counted, but doesn't spoil the low: {t:?}");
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
        let (text, [tw, th]) = words(&device, "LuxReplay is testing your PC\nPress Esc to cancel", text_size(height)).unwrap();
        let mut brightness = Vec::new();
        for (i, time) in [0.5f32, 3.0, 3.05, 11.0].into_iter().enumerate() {
            let mut c = Constants { size: [width as f32, height as f32], time, load: 4, text: [500.0, 30.0, tw, th], fps: [7, 60, 241, 1358][i], ..Constants::default() };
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
        assert!(brightness.iter().all(|b| (70..220).contains(b)), "neither black nor white: {brightness:?}"); // (alpha counts as white)
    }
}
