//! The standard Windows "choose a folder" dialog, used by the Browse button in Settings.

use windows::core::{w, HSTRING};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, IBindCtx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST,
    FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

/// Show the dialog, starting in `current` when that folder exists. `None` = cancelled or failed.
pub fn pick_folder(current: &str) -> Option<String> {
    unsafe {
        // The window toolkit has normally initialised COM already; a repeat call is harmless.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dlg.GetOptions().ok()?;
        dlg.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST).ok()?;
        let _ = dlg.SetTitle(w!("Choose where clips are saved"));
        let cur = current.trim();
        if !cur.is_empty() && std::path::Path::new(cur).is_dir() {
            if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(cur), None::<&IBindCtx>) {
                let _ = dlg.SetFolder(&item);
            }
        }
        // Cancelling makes Show return an error, which is the "no choice" case.
        dlg.Show(Some(GetForegroundWindow())).ok()?;
        let item = dlg.GetResult().ok()?;
        let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as *const _));
        path.filter(|p| !p.is_empty())
    }
}
