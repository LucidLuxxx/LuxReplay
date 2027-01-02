//! Windows' own dialogs, and what Explorer does for us.

use std::path::{Path, PathBuf};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
use windows::Win32::UI::WindowsAndMessaging::*;

fn pick(options: FILEOPENDIALOGOPTIONS, start: Option<&str>, filter: Option<(&HSTRING, &HSTRING)>) -> Option<String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        dialog.SetOptions(dialog.GetOptions().ok()? | options | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST).ok()?;
        if let Some((name, pattern)) = filter {
            dialog.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: PCWSTR(name.as_ptr()), pszSpec: PCWSTR(pattern.as_ptr()) }]).ok()?;
        }
        if let Some(Ok(item)) = start.map(|s| SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(s), None::<&IBindCtx>)) {
            let _ = dialog.SetFolder(&item);
        }
        dialog.Show(Some(GetForegroundWindow())).ok()?; // cancelling is an error
        let name = dialog.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as _));
        path.filter(|p| !p.is_empty())
    }
}

pub fn pick_folder(current: &str) -> Option<String> {
    pick(FOS_PICKFOLDERS, Some(current), None)
}

/// `pattern` as in "*.a;*.b".
pub fn pick_file(name: &str, pattern: &str) -> Option<PathBuf> {
    pick(FOS_FILEMUSTEXIST, None, Some((&name.into(), &pattern.into()))).map(PathBuf::from)
}

/// Where to save a file, as "name.ending". Windows asks before it replaces one.
pub fn pick_new_file(name: &str, kind: &str, ending: &str) -> Option<PathBuf> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let dialog: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        dialog.SetOptions(dialog.GetOptions().ok()? | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_OVERWRITEPROMPT).ok()?;
        let (kind, pattern) = (HSTRING::from(kind), HSTRING::from(format!("*.{ending}")));
        dialog.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: PCWSTR(kind.as_ptr()), pszSpec: PCWSTR(pattern.as_ptr()) }]).ok()?;
        dialog.SetDefaultExtension(&HSTRING::from(ending)).ok()?;
        dialog.SetFileName(&HSTRING::from(format!("{name}.{ending}"))).ok()?;
        dialog.Show(Some(GetForegroundWindow())).ok()?; // cancelling is an error
        let path = dialog.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let text = path.to_string().ok();
        CoTaskMemFree(Some(path.0 as _));
        text.filter(|p| !p.is_empty()).map(PathBuf::from)
    }
}

/// Opens the folder of a file in Explorer, with the file selected.
pub fn reveal(file: &Path) -> Result<(), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let item = ILCreateFromPathW(&HSTRING::from(file));
        if item.is_null() {
            return Err(format!("{} isn't there.", file.display()));
        }
        // (Without a list of files, the item itself is what gets selected.)
        let done = SHOpenFolderAndSelectItems(item, None, 0);
        ILFree(Some(item));
        done.map_err(|e| format!("The folder could not be opened: {e}"))
    }
}

const TEXT: u32 = 13; // CF_UNICODETEXT

/// Explorer's window with this folder in it, moved below the window `title`, and both in front of everything else. They go to
/// the left side of the monitor that is in use, so that a browser can be seen next to them.
///
/// Programs may not simply come to the front on Windows, but they may stay on top.
pub struct Pinned {
    hwnd: isize,
    before: RECT,
}

impl Pinned {
    /// Waits for it for a while.
    pub fn new(folder: &str, title: &str) -> Option<Pinned> {
        let found = (0..40).find_map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(200));
            explorer(folder)
        })?;
        unsafe {
            let monitor = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY);
            let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            GetMonitorInfoW(monitor, &mut info).ok().ok()?;
            let w = info.rcWork;
            let (mut y, mut width) = (w.top + 12, (w.right - w.left) * 2 / 5);
            let _ = ShowWindow(found, SW_SHOWNOACTIVATE); // not maximized
            let mut before = RECT::default();
            GetWindowRect(found, &mut before).ok()?;
            if let Ok(own) = FindWindowW(PCWSTR::null(), &HSTRING::from(title)) {
                let _ = SetWindowPos(own, Some(HWND_TOPMOST), w.left + 12, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
                let mut r = RECT::default();
                let _ = GetWindowRect(own, &mut r);
                y = r.bottom + 4;
                width = width.max(r.right - r.left);
            }
            let height = ((w.bottom - w.top) * 2 / 5).min(w.bottom - y);
            let _ = SetWindowPos(found, Some(HWND_TOPMOST), w.left + 12, y, width, height, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            Some(Pinned { hwnd: found.0 as isize, before })
        }
    }
}

impl Drop for Pinned {
    /// As it was, and out of the way.
    fn drop(&mut self) {
        let (h, r) = (HWND(self.hwnd as _), self.before);
        unsafe {
            let _ = SetWindowPos(h, Some(HWND_NOTOPMOST), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE);
            let _ = ShowWindowAsync(h, SW_SHOWMINNOACTIVE);
        }
    }
}

/// (Its title is the folder's name or, if Explorer is set so, the whole path; some versions of Windows add a few words.)
fn explorer(folder: &str) -> Option<HWND> {
    unsafe {
        let mut h = HWND::default();
        loop {
            h = FindWindowExW(None, Some(h), w!("CabinetWClass"), PCWSTR::null()).ok().filter(|h| !h.is_invalid())?;
            let mut title = [0u16; 256];
            GetWindowTextW(h, &mut title);
            if crate::monitors::text(&title).contains(folder) {
                return Some(h);
            }
        }
    }
}

/// A menu at the mouse: number, text, and whether it can be chosen. The number of the chosen one, or 0.
pub fn menu(items: &[(usize, String, bool)]) -> usize {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return 0 };
        for (id, text, on) in items {
            let _ = AppendMenuW(m, if *on { MF_STRING } else { MF_STRING | MF_GRAYED }, *id, &HSTRING::from(text.replace('&', "&&")));
        }
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        let chosen = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, at.x, at.y, None, GetActiveWindow(), None);
        let _ = DestroyMenu(m);
        chosen.0 as usize
    }
}

/// Puts a text into the clipboard.
pub fn copy(text: &str) -> Result<(), String> {
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    let done = || unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2)?;
        let p = GlobalLock(h) as *mut u16;
        if p.is_null() {
            return Err(windows::core::Error::from_thread());
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
        let _ = GlobalUnlock(h);
        // (A window has to own it, or it can't be set.)
        // Another program may be at it for a moment.
        let mut open = OpenClipboard(Some(GetActiveWindow()));
        for _ in 0..10 {
            if open.is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            open = OpenClipboard(Some(GetActiveWindow()));
        }
        open?;
        let set = EmptyClipboard().and_then(|_| SetClipboardData(TEXT, Some(HANDLE(h.0))).map(|_| ()));
        let _ = CloseClipboard();
        set
    };
    done().map_err(|e| format!("The message could not be copied: {e}"))
}

/// Another one whenever something is copied.
pub fn copies() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

/// The text that was copied last, in any program; empty if it was something else. None while another program is at it.
pub fn copied() -> Option<String> {
    unsafe {
        if IsClipboardFormatAvailable(TEXT).is_err() {
            return Some(String::new());
        }
        OpenClipboard(None).ok()?;
        let text = GetClipboardData(TEXT).ok().and_then(|h| {
            let h = HGLOBAL(h.0);
            let p = GlobalLock(h) as *const u16;
            let text = (!p.is_null()).then(|| crate::monitors::text(std::slice::from_raw_parts(p, GlobalSize(h) / 2)));
            let _ = GlobalUnlock(h);
            text
        });
        let _ = CloseClipboard();
        text
    }
}

/// A web page, in the user's browser.
pub fn browse(url: &str) -> Result<(), String> {
    let done = unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(url), None, None, SW_SHOWNORMAL) };
    if done.0 as usize > 32 { Ok(()) } else { Err(format!("The browser could not be opened. The address is {url}")) }
}

/// Into the recycle bin.
pub fn recycle(file: &Path) -> Result<(), String> {
    // (Ends with two zeros, as it is a list.)
    let mut from: Vec<u16> = file.to_string_lossy().encode_utf16().collect();
    from.extend([0, 0]);
    let mut what = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI).0 as u16,
        ..Default::default()
    };
    let done = unsafe { SHFileOperationW(&mut what) };
    if done == 0 { Ok(()) } else { Err(format!("{} could not be deleted.", file.display())) }
}
