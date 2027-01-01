//! The monitors, by the names libobs uses for them.

use windows::core::{BOOL, PCWSTR};
use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::EDD_GET_DEVICE_INTERFACE_NAME;

#[derive(Clone, Debug)]
pub struct Monitor {
    pub id: String,
    pub name: String,
    pub size: (u32, u32),
    pub hz: u32,
    pub main: bool,
}

pub fn text(wide: &[u16]) -> String {
    String::from_utf16_lossy(wide.split(|&c| c == 0).next().unwrap_or_default())
}

pub fn all() -> Vec<Monitor> {
    unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
        (*(list.0 as *mut Vec<HMONITOR>)).push(m);
        true.into()
    }
    let mut handles: Vec<HMONITOR> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut handles as *mut _ as isize));
    }
    handles.into_iter().filter_map(describe).collect()
}

fn describe(handle: HMONITOR) -> Option<Monitor> {
    unsafe {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        GetMonitorInfoW(handle, &mut info.monitorInfo).ok().ok()?;
        let mut device = DISPLAY_DEVICEW { cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        EnumDisplayDevicesW(PCWSTR(info.szDevice.as_ptr()), 0, &mut device, EDD_GET_DEVICE_INTERFACE_NAME).ok().ok()?;
        let r = info.monitorInfo.rcMonitor;
        let size = ((r.right - r.left) as u32, (r.bottom - r.top) as u32);
        let mut mode = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
        let hz = if EnumDisplaySettingsW(PCWSTR(info.szDevice.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode).as_bool() { mode.dmDisplayFrequency } else { 0 };
        let main = info.monitorInfo.dwFlags & 1 != 0;
        let number = text(&info.szDevice).chars().filter(char::is_ascii_digit).collect::<String>();
        Some(Monitor { id: text(&device.DeviceID), name: format!("Monitor {number}: {}x{}{}", size.0, size.1, if main { " (main)" } else { "" }), size, hz, main })
    }
}

/// One that isn't connected any more is replaced by the main one.
pub fn find(id: &str) -> Option<Monitor> {
    let all = all();
    all.iter().find(|m| m.id == id).or(all.iter().find(|m| m.main)).or(all.first()).cloned()
}
