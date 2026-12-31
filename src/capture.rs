//! Screen capture with Windows Graphics Capture. Frames stay on the GPU: the capture
//! texture is converted/scaled to NV12 by the GPU's video processor and handed to the
//! hardware encoder without ever touching system RAM.

use crate::hdr::{ToneParams, HLSL};
use crate::pacer::{FrameClock, Limiter};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};
use windows::core::{s, Error, IInspectable, Interface, Result, BOOL, PCSTR, PCWSTR};
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::{E_FAIL, HMODULE, RECT};
use windows::Win32::Devices::Display::*;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{
    ID3DBlob, ID3DInclude, D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
    D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::{EnumDisplaySettingsW, DEVMODEW, ENUM_CURRENT_SETTINGS, HMONITOR};
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL};
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;

/// Textures on top of what the encoder holds: frames waiting for their tick, the one being repeated
/// and the one being captured. When all are taken a frame is dropped instead of queued, so a slow
/// encoder can never grow memory or stall the game.
pub const SPARE_SLOTS: usize = 8;

/// Buffers Windows captures into. While a game keeps the graphics card busy, a buffer stays in use for
/// several frames, and Windows skips frames when none is free. With 3, demanding encoder presets lost
/// a quarter of a 226 fps game's frames and clips got repeats; with 6 almost none are lost.
/// Above 60 fps more buffers bring no more frames. There they only made each frame wait 8 ms in the
/// encoder instead of 0.1 (P1 without B-frames).
fn capture_buffers(fps: u32) -> i32 {
    // For `optimize::run::compare_buffers`.
    if let Some(n) = std::env::var("LUXREPLAY_BUFFERS").ok().filter(|_| cfg!(debug_assertions)).and_then(|n| n.parse().ok()) {
        return n;
    }
    if fps > 60 { 3 } else { 6 }
}

/// Keeps Windows from capturing more than the clip needs. Windows copies the screen for every frame of a
/// game as long as it has a free buffer. At 300 fps those copies cost the game more than converting and
/// encoding a 60 fps clip together. So while `Saver` says so, used buffers are kept here, and only one is
/// given back per frame of the clip: the game's next frame goes into it, the others aren't copied at all.
pub struct Gate {
    buffers: usize,
    saving: AtomicBool,
    /// Frames Windows delivered.
    pub arrived: AtomicU32,
    kept: Mutex<VecDeque<Direct3D11CaptureFrame>>,
}

// Capture frames are free-threaded.
unsafe impl Send for Gate {}
unsafe impl Sync for Gate {}

impl Gate {
    fn new(buffers: i32) -> Gate {
        Gate { buffers: buffers as usize, saving: AtomicBool::new(false), arrived: AtomicU32::new(0), kept: Mutex::new(VecDeque::new()) }
    }

    fn saving(&self) -> bool {
        self.saving.load(Ordering::Relaxed)
    }

    /// Called once per frame of the clip. The buffer kept longest goes first: the graphics card is surely done
    /// with it. Under load it takes Windows a while to fill one, so a second or third may be on its way.
    pub fn tick(&self, saving: bool) {
        self.saving.store(saving, Ordering::Relaxed);
        let mut kept = self.kept.lock().unwrap();
        if !saving {
            Self::give_back(kept.drain(..));
        } else if kept.len() > self.buffers / 2 {
            Self::give_back(kept.pop_front());
        }
    }

    /// The frame has been used.
    fn done(&self, frame: Direct3D11CaptureFrame) {
        if self.saving() {
            self.kept.lock().unwrap().push_back(frame);
        } else {
            let _ = frame.Close();
        }
    }

    fn clear(&self) {
        Self::give_back(self.kept.lock().unwrap().drain(..));
    }

    fn give_back(frames: impl IntoIterator<Item = Direct3D11CaptureFrame>) {
        for f in frames {
            let _ = f.Close();
        }
    }
}

/// Where frames go, for the debug log and the debug terminal (a few relaxed atomic adds per frame).
#[derive(Default)]
pub struct Stats {
    /// Frames Windows delivered to us (the source's real frame rate).
    pub arrived: std::sync::atomic::AtomicU64,
    /// Frames handed to the encoder.
    pub kept: std::sync::atomic::AtomicU64,
    /// Dropped because the encoder had too many frames outstanding.
    pub dropped_busy: std::sync::atomic::AtomicU64,
    /// Captured frames that were superseded before reaching the encoder.
    pub superseded: std::sync::atomic::AtomicU64,
    /// Output frames that re-used the previous capture because the screen hadn't changed.
    pub duplicated: std::sync::atomic::AtomicU64,
    /// Microseconds from the time a frame was shown until Windows delivered it, in total: long when the
    /// graphics card is too busy.
    pub late_us: std::sync::atomic::AtomicU64,
    /// The rest is only kept up to date while a debug terminal is open.
    pub encoded: std::sync::atomic::AtomicU64,
    pub encoded_bytes: std::sync::atomic::AtomicU64,
    /// Output frames left out because the encoder fell too far behind.
    pub skipped: std::sync::atomic::AtomicU64,
    /// Microseconds spent in the encoder, in total and for the slowest frame since the last look.
    pub encode_us: std::sync::atomic::AtomicU64,
    pub encode_max_us: std::sync::atomic::AtomicU64,
}

pub fn fail(msg: &str) -> Error {
    Error::new(E_FAIL, msg)
}

/// Wrapper to move COM objects into threads. Everything wrapped here is free-threaded
/// (the D3D11 device is created multithread-protected).
pub struct SendCom<T>(pub T);
unsafe impl<T> Send for SendCom<T> {}
unsafe impl<T> Sync for SendCom<T> {}
impl<T> SendCom<T> {
    /// Closures must go through this (not `.0`) so they capture the whole wrapper.
    pub fn get(&self) -> &T {
        &self.0
    }
}

struct CbState {
    conv: Converter,
    tm: Option<Tonemap>,
    clock: FrameClock,
    limiter: Limiter,
    last_size: windows::Graphics::SizeInt32,
}

#[derive(Clone)]
pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
}

/// Present when the captured monitor is currently in HDR mode.
#[derive(Clone, Copy, Debug)]
pub struct HdrInfo {
    /// Windows' "SDR content brightness" for this monitor, in nits.
    pub sdr_white_nits: f32,
    /// What the display can peak at, in nits.
    pub peak_nits: f32,
}

pub struct Source {
    pub gpu: Gpu,
    pub item: GraphicsCaptureItem,
    pub native: (u32, u32),
    pub adapter_name: String,
    pub hdr: Option<HdrInfo>,
}

struct MonInfo {
    output: IDXGIOutput,
    adapter: IDXGIAdapter1,
    hmon: HMONITOR,
    left: i32,
    top: i32,
    width: u32,
    height: u32,
    /// GDI name, e.g. \\.\DISPLAY2
    device_name: [u16; 32],
    /// The 2 in \\.\DISPLAY2; monitors are numbered in this order.
    gdi_num: u32,
}

/// One connected monitor as shown in the Settings window.
pub struct MonitorEntry {
    /// 1, 2, 3... (Windows' display order); this is what `Config::monitor` stores.
    pub number: u32,
    /// Hardware name from the monitor's EDID, e.g. "Y25G-30".
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
    /// Refresh rate in Hz, rounded.
    pub refresh_hz: u32,
    /// The monitor can be switched to HDR (whether or not it is right now).
    pub hdr_capable: bool,
    /// PCI vendor id of the GPU it is connected to.
    pub gpu_vendor: u32,
}

fn gdi_number(name: &[u16; 32]) -> u32 {
    let end = name.iter().position(|&c| c == 0).unwrap_or(32);
    let s = String::from_utf16_lossy(&name[..end]);
    s.rfind("DISPLAY").and_then(|i| s[i + 7..].parse().ok()).unwrap_or(u32::MAX)
}

/// The GDI name of a monitor; `index` as in `Config::monitor`.
pub fn monitor_device(index: u32) -> Option<[u16; 32]> {
    let mons = list_monitors().ok().filter(|m| !m.is_empty())?;
    Some(pick_monitor(&mons, index).device_name)
}

fn list_monitors() -> Result<Vec<MonInfo>> {
    monitors_of(&unsafe { CreateDXGIFactory1()? })
}

fn monitors_of(factory: &IDXGIFactory1) -> Result<Vec<MonInfo>> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(i) } {
        let mut j = 0;
        while let Ok(output) = unsafe { adapter.EnumOutputs(j) } {
            let desc = unsafe { output.GetDesc()? };
            if desc.AttachedToDesktop.as_bool() {
                let r = desc.DesktopCoordinates;
                out.push(MonInfo {
                    output: output.clone(),
                    adapter: adapter.clone(),
                    hmon: desc.Monitor,
                    left: r.left,
                    top: r.top,
                    width: (r.right - r.left).max(0) as u32,
                    height: (r.bottom - r.top).max(0) as u32,
                    device_name: desc.DeviceName,
                    gdi_num: gdi_number(&desc.DeviceName),
                });
            }
            j += 1;
        }
        i += 1;
    }
    out.sort_by_key(|m| m.gdi_num); // same order as the numbers Windows shows in Display settings
    Ok(out)
}

fn primary_index(mons: &[MonInfo]) -> usize {
    mons.iter().position(|m| m.left == 0 && m.top == 0).unwrap_or(0)
}

/// 0 = primary; 1..=N = that monitor; anything else (e.g. a monitor that was unplugged) = primary.
fn pick_monitor(mons: &[MonInfo], index: u32) -> &MonInfo {
    &mons[crate::config::resolve_monitor(index, mons.len(), primary_index(mons))]
}

/// The monitors that are connected right now, numbered the way Windows numbers them.
pub fn monitor_entries() -> Vec<MonitorEntry> {
    let Ok(mons) = list_monitors() else { return Vec::new() };
    let primary = primary_index(&mons);
    mons.iter()
        .enumerate()
        .map(|(i, m)| MonitorEntry {
            number: i as u32 + 1,
            name: friendly_name(&m.device_name).unwrap_or_else(|| format!("Display {}", i + 1)),
            width: m.width,
            height: m.height,
            primary: i == primary,
            refresh_hz: refresh_hz(&m.device_name),
            hdr_capable: output_is_hdr(&m.output) || hdr_capable(&m.device_name),
            gpu_vendor: unsafe { m.adapter.GetDesc1() }.map(|d| d.VendorId).unwrap_or(0),
        })
        .collect()
}

/// Left, top, width and height of a monitor on the desktop; `index` as in `Config::monitor`.
pub fn monitor_rect(index: u32) -> Option<(i32, i32, u32, u32)> {
    let mons = list_monitors().ok().filter(|m| !m.is_empty())?;
    let m = pick_monitor(&mons, index);
    Some((m.left, m.top, m.width, m.height))
}

/// The active display path (adapter + source + target ids) for a GDI device name like \\.\DISPLAY1.
fn display_path_for(device_name: &[u16; 32]) -> Option<DISPLAYCONFIG_PATH_INFO> {
    unsafe {
        let (mut np, mut nm) = (0u32, 0u32);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm).0 != 0 {
            return None;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut np, paths.as_mut_ptr(), &mut nm, modes.as_mut_ptr(), None).0 != 0 {
            return None;
        }
        let want = &device_name[..device_name.iter().position(|&c| c == 0).unwrap_or(32)];
        for p in paths.iter().take(np as usize) {
            let mut name = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            name.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
            name.header.size = std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
            name.header.adapterId = p.sourceInfo.adapterId;
            name.header.id = p.sourceInfo.id;
            if DisplayConfigGetDeviceInfo(&mut name.header) != 0 {
                continue;
            }
            let got = &name.viewGdiDeviceName[..name.viewGdiDeviceName.iter().position(|&c| c == 0).unwrap_or(32)];
            if got == want {
                return Some(*p);
            }
        }
        None
    }
}

fn refresh_hz(device_name: &[u16; 32]) -> u32 {
    let mut mode = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
    let ok = unsafe { EnumDisplaySettingsW(PCWSTR(device_name.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode) }.as_bool();
    // 0 and 1 mean "the hardware default"
    if ok && mode.dmDisplayFrequency > 1 { mode.dmDisplayFrequency } else { 60 }
}

fn hdr_capable(device_name: &[u16; 32]) -> bool {
    let Some(p) = display_path_for(device_name) else { return false };
    let mut info = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO::default();
    info.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO;
    info.header.size = std::mem::size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>() as u32;
    info.header.adapterId = p.targetInfo.adapterId;
    info.header.id = p.targetInfo.id;
    // bit 0 = advancedColorSupported
    unsafe { DisplayConfigGetDeviceInfo(&mut info.header) == 0 && info.Anonymous.value & 1 != 0 }
}

/// Windows' "SDR content brightness" for the monitor with this GDI name (e.g. \\.\DISPLAY1), in nits.
fn sdr_white_nits(device_name: &[u16; 32]) -> Option<f32> {
    let p = display_path_for(device_name)?;
    unsafe {
        let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL::default();
        white.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL;
        white.header.size = std::mem::size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32;
        white.header.adapterId = p.targetInfo.adapterId;
        white.header.id = p.targetInfo.id;
        if DisplayConfigGetDeviceInfo(&mut white.header) == 0 && white.SDRWhiteLevel > 0 {
            return Some(white.SDRWhiteLevel as f32 / 1000.0 * 80.0); // 1000 = 80 nits
        }
        None
    }
}

/// The monitor's own name from its EDID (what Windows shows in Advanced display settings).
fn friendly_name(device_name: &[u16; 32]) -> Option<String> {
    let p = display_path_for(device_name)?;
    unsafe {
        let mut t = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
        t.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
        t.header.size = std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
        t.header.adapterId = p.targetInfo.adapterId;
        t.header.id = p.targetInfo.id;
        if DisplayConfigGetDeviceInfo(&mut t.header) != 0 {
            return None;
        }
        let n = &t.monitorFriendlyDeviceName;
        let s = String::from_utf16_lossy(&n[..n.iter().position(|&c| c == 0).unwrap_or(n.len())]);
        let s = s.trim();
        if s.is_empty() {
            None
        } else {
            Some(s.to_string())
        }
    }
}

fn hdr_info(output: &IDXGIOutput) -> Option<HdrInfo> {
    let o6: IDXGIOutput6 = output.cast().ok()?;
    let d = unsafe { o6.GetDesc1().ok()? };
    if d.ColorSpace != DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020 {
        return None; // SDR mode
    }
    Some(HdrInfo {
        sdr_white_nits: sdr_white_nits(&d.DeviceName).unwrap_or(200.0),
        peak_nits: if d.MaxLuminance > 100.0 { d.MaxLuminance } else { 1000.0 },
    })
}

/// Just the colour-space check; unlike `hdr_info` it skips the (slower) SDR-white-level lookup.
fn output_is_hdr(output: &IDXGIOutput) -> bool {
    let Ok(o6) = output.cast::<IDXGIOutput6>() else { return false };
    unsafe { o6.GetDesc1() }.map(|d| d.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020).unwrap_or(false)
}

/// Notices HDR being switched on/off (Win+Alt+B) while recording. Going through all graphics cards and
/// monitors is slow and holds locks a game may need, so it is only done again when Windows says that
/// something has changed.
#[derive(Default)]
pub struct HdrWatch {
    /// The factory knows about changes since it was made; for which monitor, and the answer.
    known: Option<(IDXGIFactory1, u32, bool)>,
}

impl HdrWatch {
    pub fn is_hdr(&mut self, index: u32) -> bool {
        if let Some((factory, i, hdr)) = &self.known {
            if *i == index && unsafe { factory.IsCurrent() }.as_bool() {
                return *hdr;
            }
        }
        self.known = None;
        let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else { return false };
        let hdr = match monitors_of(&factory) {
            Ok(m) if !m.is_empty() => output_is_hdr(&pick_monitor(&m, index).output),
            _ => return false,
        };
        self.known = Some((factory, index, hdr));
        hdr
    }
}

/// `index` 0 = primary monitor, 1.. = the monitors in DXGI order.
pub fn open_source(index: u32) -> Result<Source> {
    let mons = list_monitors()?;
    if mons.is_empty() {
        return Err(fail("no monitors found"));
    }
    let mon = pick_monitor(&mons, index);

    let adapter_name = unsafe {
        let d = mon.adapter.GetDesc1()?;
        let end = d.Description.iter().position(|&c| c == 0).unwrap_or(d.Description.len());
        String::from_utf16_lossy(&d.Description[..end])
    };

    let mut device: Option<ID3D11Device> = None;
    let mut context: Option<ID3D11DeviceContext> = None;
    unsafe {
        D3D11CreateDevice(
            &mon.adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
    }
    let device = device.ok_or_else(|| fail("no D3D11 device"))?;
    let context = context.ok_or_else(|| fail("no D3D11 context"))?;
    // Required because the encoder and the capture callback share this device.
    let mt: ID3D11Multithread = context.cast()?;
    unsafe {
        let _ = mt.SetMultithreadProtected(true);
    }

    let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
    let item: GraphicsCaptureItem = unsafe { interop.CreateForMonitor(mon.hmon)? };
    let size = item.Size()?;
    Ok(Source {
        gpu: Gpu { device, context },
        item,
        native: (size.Width.max(2) as u32, size.Height.max(2) as u32),
        adapter_name,
        hdr: hdr_info(&mon.output),
    })
}

/// A ring of NV12 textures the video processor writes into and the encoder reads from.
pub struct Nv12Pool {
    textures: Vec<ID3D11Texture2D>,
    views: Vec<ID3D11VideoProcessorOutputView>,
    /// Users per texture; only a texture with none may be written to.
    users: Vec<AtomicU32>,
}

/// A share in one texture of the pool. The texture is reused once every `Slot` for it is dropped.
pub struct Slot {
    pool: Arc<Nv12Pool>,
    index: usize,
}

impl Slot {
    pub fn texture(&self) -> &ID3D11Texture2D {
        &self.pool.textures[self.index]
    }

    fn view(&self) -> &ID3D11VideoProcessorOutputView {
        &self.pool.views[self.index]
    }
}

impl Clone for Slot {
    fn clone(&self) -> Self {
        self.pool.users[self.index].fetch_add(1, Ordering::Relaxed);
        Slot { pool: self.pool.clone(), index: self.index }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.pool.users[self.index].fetch_sub(1, Ordering::Release);
    }
}

unsafe impl Send for Nv12Pool {}
unsafe impl Sync for Nv12Pool {}

impl Nv12Pool {
    fn new(gpu: &Gpu, venum: &ID3D11VideoProcessorEnumerator, vdev: &ID3D11VideoDevice, w: u32, h: u32, count: usize) -> Result<Self> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut textures = Vec::new();
        let mut views = Vec::new();
        for _ in 0..count {
            let mut tex: Option<ID3D11Texture2D> = None;
            unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut tex))? };
            let tex = tex.ok_or_else(|| fail("CreateTexture2D returned nothing"))?;
            let vdesc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 } },
            };
            let mut view: Option<ID3D11VideoProcessorOutputView> = None;
            unsafe { vdev.CreateVideoProcessorOutputView(&tex, venum, &vdesc, Some(&mut view))? };
            views.push(view.ok_or_else(|| fail("no output view"))?);
            textures.push(tex);
        }
        let users = (0..count).map(|_| AtomicU32::new(0)).collect();
        Ok(Nv12Pool { textures, views, users })
    }

    /// An unused texture, or None while all of them are busy.
    fn acquire(self: &Arc<Self>) -> Option<Slot> {
        let index = self.users.iter().position(|u| u.compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed).is_ok())?;
        Some(Slot { pool: self.clone(), index })
    }
}

pub struct FrameJob {
    pub slot: Slot,
    pub pts: i64,
}

struct Converter {
    vdev: ID3D11VideoDevice,
    vctx: ID3D11VideoContext,
    venum: ID3D11VideoProcessorEnumerator,
    vproc: ID3D11VideoProcessor,
}

impl Converter {
    fn new(gpu: &Gpu, native: (u32, u32), out: (u32, u32), fps: u32, slots: usize) -> Result<(Self, Nv12Pool)> {
        let vdev: ID3D11VideoDevice = gpu.device.cast()?;
        let vctx: ID3D11VideoContext = gpu.context.cast()?;
        let cd = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: DXGI_RATIONAL { Numerator: fps, Denominator: 1 },
            InputWidth: native.0,
            InputHeight: native.1,
            OutputFrameRate: DXGI_RATIONAL { Numerator: fps, Denominator: 1 },
            OutputWidth: out.0,
            OutputHeight: out.1,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        let venum = unsafe { vdev.CreateVideoProcessorEnumerator(&cd)? };
        let vproc = unsafe { vdev.CreateVideoProcessor(&venum, 0)? };
        let pool = Nv12Pool::new(gpu, &venum, &vdev, out.0, out.1, slots)?;

        unsafe {
            // RGB (full range) in -> BT.709 limited-range YCbCr out.
            let cs_in = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 };
            let cs_out = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: (1 << 2) | (1 << 4) };
            vctx.VideoProcessorSetStreamColorSpace(&vproc, 0, &cs_in);
            vctx.VideoProcessorSetOutputColorSpace(&vproc, &cs_out);
            vctx.VideoProcessorSetStreamAutoProcessingMode(&vproc, 0, false);
            let dst = RECT { left: 0, top: 0, right: out.0 as i32, bottom: out.1 as i32 };
            vctx.VideoProcessorSetStreamDestRect(&vproc, 0, true, Some(&dst));
            vctx.VideoProcessorSetOutputTargetRect(&vproc, true, Some(&dst));
        }
        Ok((
            Converter { vdev, vctx, venum, vproc },
            pool,
        ))
    }

    fn blt(&mut self, src: &ID3D11Texture2D, out_view: &ID3D11VideoProcessorOutputView) -> Result<()> {
        unsafe {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            src.GetDesc(&mut d);
            let src_rect = RECT { left: 0, top: 0, right: d.Width as i32, bottom: d.Height as i32 };
            self.vctx.VideoProcessorSetStreamSourceRect(&self.vproc, 0, true, Some(&src_rect));

            let idesc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                FourCC: 0,
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: 0 },
                },
            };
            let mut in_view: Option<ID3D11VideoProcessorInputView> = None;
            self.vdev.CreateVideoProcessorInputView(src, &self.venum, &idesc, Some(&mut in_view))?;
            let in_view = in_view.ok_or_else(|| fail("no input view"))?;

            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM::default();
            stream.Enable = BOOL(1);
            stream.pInputSurface = std::mem::ManuallyDrop::new(Some(in_view));
            let streams = [stream];
            let r = self.vctx.VideoProcessorBlt(&self.vproc, out_view, 0, &streams);
            // reclaim the view we put in the ManuallyDrop so it is released
            let [mut s] = streams;
            std::mem::ManuallyDrop::drop(&mut s.pInputSurface);
            r
        }
    }
}

/// Draws the HDR (scRGB, 16-bit float) capture frame through the tone-mapping shader into an
/// ordinary 8-bit BGRA texture, which then goes through the video processor like before.
struct Tonemap {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    cb: ID3D11Buffer,
    sampler: ID3D11SamplerState,
    pub target: ID3D11Texture2D,
    rtv: ID3D11RenderTargetView,
    size: (u32, u32),
}

pub fn compile(source: &str, entry: PCSTR, profile: PCSTR) -> std::result::Result<Vec<u8>, String> {
    unsafe {
        let mut code: Option<ID3DBlob> = None;
        let mut errs: Option<ID3DBlob> = None;
        let r = D3DCompile(
            source.as_ptr() as *const _,
            source.len(),
            PCSTR::null(),
            None,
            None::<&ID3DInclude>,
            entry,
            profile,
            0,
            0,
            &mut code,
            Some(&mut errs),
        );
        let blob_bytes = |b: &ID3DBlob| std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize()).to_vec();
        match (r, code) {
            (Ok(()), Some(c)) => Ok(blob_bytes(&c)),
            (r, _) => {
                let msg = errs.map(|e| String::from_utf8_lossy(&blob_bytes(&e)).trim().to_string()).unwrap_or_default();
                Err(format!("shader compile failed: {} {}", r.err().map(|e| e.to_string()).unwrap_or_default(), msg))
            }
        }
    }
}

impl Tonemap {
    fn new(gpu: &Gpu, size: (u32, u32), params: ToneParams) -> std::result::Result<Self, String> {
        let e = |what: &str, err: Error| format!("{what}: {err}");
        let vs_code = compile(HLSL, s!("vs_main"), s!("vs_5_0"))?;
        let ps_code = compile(HLSL, s!("ps_main"), s!("ps_5_0"))?;
        unsafe {
            let d = &gpu.device;
            let mut vs = None;
            d.CreateVertexShader(&vs_code, None, Some(&mut vs)).map_err(|x| e("CreateVertexShader", x))?;
            let mut ps = None;
            d.CreatePixelShader(&ps_code, None, Some(&mut ps)).map_err(|x| e("CreatePixelShader", x))?;

            let data = [params.scale, params.knee, params.w, 0.0f32];
            let bd = D3D11_BUFFER_DESC {
                ByteWidth: 16,
                Usage: D3D11_USAGE_IMMUTABLE,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
                StructureByteStride: 0,
            };
            let sd = D3D11_SUBRESOURCE_DATA { pSysMem: data.as_ptr() as *const _, SysMemPitch: 0, SysMemSlicePitch: 0 };
            let mut cb = None;
            d.CreateBuffer(&bd, Some(&sd), Some(&mut cb)).map_err(|x| e("CreateBuffer", x))?;

            let smp = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                MipLODBias: 0.0,
                MaxAnisotropy: 1,
                ComparisonFunc: D3D11_COMPARISON_NEVER,
                BorderColor: [0.0; 4],
                MinLOD: 0.0,
                MaxLOD: D3D11_FLOAT32_MAX,
            };
            let mut sampler = None;
            d.CreateSamplerState(&smp, Some(&mut sampler)).map_err(|x| e("CreateSamplerState", x))?;

            let td = D3D11_TEXTURE2D_DESC {
                Width: size.0,
                Height: size.1,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut target = None;
            d.CreateTexture2D(&td, None, Some(&mut target)).map_err(|x| e("CreateTexture2D", x))?;
            let target: ID3D11Texture2D = target.ok_or("no target texture")?;
            let mut rtv = None;
            d.CreateRenderTargetView(&target, None, Some(&mut rtv)).map_err(|x| e("CreateRenderTargetView", x))?;

            Ok(Tonemap {
                vs: vs.ok_or("no vertex shader")?,
                ps: ps.ok_or("no pixel shader")?,
                cb: cb.ok_or("no constant buffer")?,
                sampler: sampler.ok_or("no sampler")?,
                target,
                rtv: rtv.ok_or("no render target view")?,
                size,
            })
        }
    }

    fn run(&self, gpu: &Gpu, src: &ID3D11Texture2D) -> Result<()> {
        unsafe {
            let mut srv: Option<ID3D11ShaderResourceView> = None;
            gpu.device.CreateShaderResourceView(src, None, Some(&mut srv))?;
            let c = &gpu.context;
            c.OMSetRenderTargets(Some(&[Some(self.rtv.clone())]), None);
            c.RSSetViewports(Some(&[D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: self.size.0 as f32,
                Height: self.size.1 as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]));
            c.IASetInputLayout(None);
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.VSSetShader(&self.vs, None);
            c.PSSetShader(&self.ps, None);
            c.PSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
            c.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            c.PSSetShaderResources(0, Some(&[srv]));
            c.Draw(3, 0);
            // don't keep the capture texture bound
            c.PSSetShaderResources(0, Some(&[None]));
            c.OMSetRenderTargets(None, None);
        }
        Ok(())
    }
}

pub struct Capture {
    session: GraphicsCaptureSession,
    pool: Direct3D11CaptureFramePool,
    token: i64,
    pub gate: Arc<Gate>,
    /// Set when HDR conversion could not be set up and capture fell back to plain 8-bit.
    pub warning: Option<String>,
}

impl Capture {
    pub fn start(
        src: &Source,
        out: (u32, u32),
        fps: u32,
        cursor: bool,
        tone: Option<ToneParams>,
        slots: usize,
        tx: SyncSender<FrameJob>,
        stats: Arc<Stats>,
    ) -> Result<Capture> {
        let (conv, pool_tex) = Converter::new(&src.gpu, src.native, out, fps, slots)?;
        let mut warning = None;
        let tm = match tone {
            Some(p) => match Tonemap::new(&src.gpu, src.native, p) {
                Ok(t) => Some(t),
                Err(e) => {
                    crate::log!("HDR conversion unavailable: {}", e);
                    warning = Some(format!("HDR to SDR conversion is unavailable ({e}). Clips will look washed out."));
                    None
                }
            },
            None => None,
        };
        // HDR path captures 16-bit float scRGB; everything else stays on cheap 8-bit BGRA.
        let fmt = if tm.is_some() { DirectXPixelFormat::R16G16B16A16Float } else { DirectXPixelFormat::B8G8R8A8UIntNormalized };
        let nv12 = Arc::new(pool_tex);

        let dxgi: IDXGIDevice = src.gpu.device.cast()?;
        let winrt_dev: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)? }.cast()?;
        let size = src.item.Size()?;
        let buffers = capture_buffers(fps);
        let frame_pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &winrt_dev,
            fmt,
            buffers,
            size,
        )?;

        let nv12_cb = nv12;
        let dev_cb = SendCom(winrt_dev.clone());
        let gpu_cb = SendCom(src.gpu.clone());
        let gate = Arc::new(Gate::new(buffers));
        let gate_cb = gate.clone();
        let state = SendCom(std::sync::Mutex::new(CbState { conv, tm, clock: FrameClock::new(fps), limiter: Limiter::new(fps), last_size: size }));
        let handler = TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(move |sender, _| {
            let Some(pool) = sender.as_ref() else { return Ok(()) };
            // This runs on a thread-pool thread; make sure a CPU-hungry game can't starve it.
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
            }
            let frame = pool.TryGetNextFrame()?;
            stats.arrived.fetch_add(1, Ordering::Relaxed);
            gate_cb.arrived.fetch_add(1, Ordering::Relaxed);
            let stamp = frame.SystemRelativeTime()?.duration;
            let arrived = crate::audio::now_hns();
            stats.late_us.fetch_add((arrived - stamp).max(0) as u64 / 10, Ordering::Relaxed);
            let mut guard = state.get().lock().unwrap();
            let st = &mut *guard;

            let pts = st.clock.time(stamp, arrived);
            if !st.limiter.accept(pts) && !gate_cb.saving() {
                gate_cb.done(frame);
                return Ok(());
            }
            let Some(slot) = nv12_cb.acquire() else {
                stats.dropped_busy.fetch_add(1, Ordering::Relaxed);
                gate_cb.done(frame);
                return Ok(());
            };

            let cs = frame.ContentSize()?;
            if cs.Width != st.last_size.Width || cs.Height != st.last_size.Height {
                st.last_size = cs;
                gate_cb.clear();
                pool.Recreate(dev_cb.get(), fmt, buffers, cs)?;
            }

            let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
            let tex: ID3D11Texture2D = unsafe { access.GetInterface()? };
            match &st.tm {
                Some(tm) => {
                    tm.run(gpu_cb.get(), &tex)?;
                    st.conv.blt(&tm.target, slot.view())?;
                }
                None => st.conv.blt(&tex, slot.view())?,
            }
            gate_cb.done(frame);

            if tx.try_send(FrameJob { slot, pts }).is_err() {
                stats.dropped_busy.fetch_add(1, Ordering::Relaxed);
            } else {
                stats.kept.fetch_add(1, Ordering::Relaxed);
            }
            Ok(())
        });
        let token = frame_pool.FrameArrived(&handler)?;

        let session = frame_pool.CreateCaptureSession(&src.item)?;
        let _ = session.SetIsCursorCaptureEnabled(cursor);
        let _ = session.SetIsBorderRequired(false); // Windows 11: no yellow capture border
        // Without this Windows delivers at most 60 fps. It has to be (almost) zero: already with 1 ms, Windows left out
        // every second frame of many games, 47 instead of 93 per second for example, and the clip stuttered.
        let _ = session.SetMinUpdateInterval(TimeSpan { duration: 1 });
        session.StartCapture()?;
        Ok(Capture { session, pool: frame_pool, token, gate, warning })
    }

    pub fn stop(self) {
        let _ = self.pool.RemoveFrameArrived(self.token);
        let _ = self.session.Close();
        self.gate.clear();
        let _ = self.pool.Close();
    }
}
