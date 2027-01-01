//! "Start with Windows": an entry under the user's Run key, which Windows also lists in Task Manager > Startup apps.

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::*;

const KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const NAME: PCWSTR = w!("LuxReplay");

fn command() -> Option<String> {
    Some(format!("\"{}\"", std::env::current_exe().ok()?.display()))
}

/// On, and for this copy of the program.
pub fn enabled() -> bool {
    let mut buffer = [0u16; 1024];
    let mut size = std::mem::size_of_val(&buffer) as u32;
    let found = unsafe { RegGetValueW(HKEY_CURRENT_USER, KEY, NAME, RRF_RT_REG_SZ, None, Some(buffer.as_mut_ptr() as _), Some(&mut size)) };
    found == ERROR_SUCCESS && command().is_some_and(|c| c.eq_ignore_ascii_case(&crate::monitors::text(&buffer)))
}

pub fn set(on: bool) -> Result<(), String> {
    let result = unsafe {
        if on {
            let text: Vec<u16> = command().ok_or("The program's own path is unknown.")?.encode_utf16().chain([0]).collect();
            RegSetKeyValueW(HKEY_CURRENT_USER, KEY, NAME, REG_SZ.0, Some(text.as_ptr() as _), (text.len() * 2) as u32)
        } else {
            match RegDeleteKeyValueW(HKEY_CURRENT_USER, KEY, NAME) {
                ERROR_FILE_NOT_FOUND => ERROR_SUCCESS,
                other => other,
            }
        }
    };
    result.ok().map_err(|e| format!("\"Start with Windows\" could not be changed: {}", e.message()))
}
