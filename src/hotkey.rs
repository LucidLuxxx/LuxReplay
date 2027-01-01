//! Names of keys, and finding out which ones are held down.

use crate::config::Hotkey;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

impl Hotkey {
    pub fn modifiers(&self) -> HOT_KEY_MODIFIERS {
        let mut m = MOD_NOREPEAT;
        for (on, flag) in [(self.ctrl, MOD_CONTROL), (self.shift, MOD_SHIFT), (self.alt, MOD_ALT)] {
            if on {
                m |= flag;
            }
        }
        m
    }

    /// Empty if there is none.
    pub fn label(&self) -> String {
        if self.key == 0 {
            return String::new();
        }
        let mut s = String::new();
        for (on, name) in [(self.ctrl, "Ctrl+"), (self.shift, "Shift+"), (self.alt, "Alt+")] {
            if on {
                s += name;
            }
        }
        s + &key_name(self.key)
    }

    /// The combination that is held down now, once it contains a key that isn't just a modifier.
    pub fn pressed() -> Option<Hotkey> {
        let down = |k: u32| unsafe { GetAsyncKeyState(k as i32) } < 0;
        // (Mouse buttons come before 8; 0x10 to 0x12, 0x5B, 0x5C and 0xA0 to 0xA5 are modifiers.)
        let key = (0x08..0xFF).find(|&k| !matches!(k, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5) && down(k))?;
        Some(Hotkey { ctrl: down(0x11), shift: down(0x10), alt: down(0x12), key })
    }

    /// Letters and the like alone would be lost to every other program.
    pub fn usable(&self) -> bool {
        self.ctrl || self.alt || matches!(self.key, 0x13 | 0x21..=0x24 | 0x2C..=0x2E | 0x60..=0x87 | 0x91)
    }
}

fn key_name(key: u32) -> String {
    match key {
        0x70..=0x87 => return format!("F{}", key - 0x6F),
        0x60..=0x69 => return format!("Num {}", key - 0x60),
        0x13 => return "Pause".into(),
        0x2C => return "Print Screen".into(),
        _ => {}
    }
    unsafe {
        let mut code = MapVirtualKeyW(key, MAPVK_VK_TO_VSC) << 16;
        if matches!(key, 0x21..=0x28 | 0x2D | 0x2E | 0x6F | 0x90) {
            code |= 1 << 24; // the block of keys between letters and numbers
        }
        let mut name = [0u16; 64];
        match GetKeyNameTextW(code as i32, &mut name) {
            0 => format!("Key {key}"),
            n => String::from_utf16_lossy(&name[..n as usize]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_have_names_and_single_letters_are_refused() {
        let k = |ctrl, key| Hotkey { ctrl, key, ..Default::default() };
        assert_eq!(k(true, 0x79).label(), "Ctrl+F10");
        assert_eq!(k(false, 0).label(), "");
        assert!(k(true, 0x22).label().len() > "Ctrl+".len());
        assert!(!k(false, 0x41).usable() && k(true, 0x41).usable() && k(false, 0x79).usable());
    }
}
