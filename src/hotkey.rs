//! Hotkey strings like "Ctrl+Shift+F10" <-> (modifiers, virtual-key code).

pub const MOD_ALT: u32 = 0x0001;
pub const MOD_CONTROL: u32 = 0x0002;
pub const MOD_SHIFT: u32 = 0x0004;
pub const MOD_WIN: u32 = 0x0008;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hotkey {
    pub modifiers: u32,
    pub vk: u32,
}

/// Canonical key names and their Windows virtual-key codes.
const KEYS: &[(&str, u32)] = &[
    ("Space", 0x20),
    ("Tab", 0x09),
    ("Enter", 0x0D),
    ("Backspace", 0x08),
    ("Pause", 0x13),
    ("PrintScreen", 0x2C),
    ("ScrollLock", 0x91),
    ("Insert", 0x2D),
    ("Delete", 0x2E),
    ("Home", 0x24),
    ("End", 0x23),
    ("PageUp", 0x21),
    ("PageDown", 0x22),
    ("Left", 0x25),
    ("Up", 0x26),
    ("Right", 0x27),
    ("Down", 0x28),
    ("Minus", 0xBD),
    ("Equals", 0xBB),
    ("Comma", 0xBC),
    ("Period", 0xBE),
    ("Semicolon", 0xBA),
    ("Quote", 0xDE),
    ("Slash", 0xBF),
    ("Backslash", 0xDC),
    ("Backtick", 0xC0),
    ("OpenBracket", 0xDB),
    ("CloseBracket", 0xDD),
];

pub fn vk_from_name(name: &str) -> Option<u32> {
    let up = name.to_ascii_uppercase();
    let b = up.as_bytes();
    if b.len() == 1 && (b[0].is_ascii_uppercase() || b[0].is_ascii_digit()) {
        return Some(b[0] as u32); // VK codes for A-Z / 0-9 equal their ASCII codes
    }
    if let Some(n) = up.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()) {
        if (1..=24).contains(&n) {
            return Some(0x70 + n - 1);
        }
    }
    KEYS.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|&(_, vk)| vk)
}

pub fn name_from_vk(vk: u32) -> Option<String> {
    if (0x41..=0x5A).contains(&vk) || (0x30..=0x39).contains(&vk) {
        return Some((vk as u8 as char).to_string());
    }
    if (0x70..=0x87).contains(&vk) {
        return Some(format!("F{}", vk - 0x70 + 1));
    }
    KEYS.iter().find(|&&(_, v)| v == vk).map(|&(k, _)| k.to_string())
}

pub fn parse(s: &str) -> Option<Hotkey> {
    let mut modifiers = 0;
    let mut vk = None;
    for part in s.split('+').map(str::trim).filter(|p| !p.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => modifiers |= MOD_CONTROL,
            "alt" => modifiers |= MOD_ALT,
            "shift" => modifiers |= MOD_SHIFT,
            "win" | "windows" | "super" => modifiers |= MOD_WIN,
            _ => {
                if vk.is_some() {
                    return None;
                }
                vk = Some(vk_from_name(part)?);
            }
        }
    }
    Some(Hotkey { modifiers, vk: vk? })
}

pub fn format(h: Hotkey) -> String {
    let mut parts: Vec<String> = Vec::new();
    if h.modifiers & MOD_CONTROL != 0 {
        parts.push("Ctrl".into());
    }
    if h.modifiers & MOD_ALT != 0 {
        parts.push("Alt".into());
    }
    if h.modifiers & MOD_SHIFT != 0 {
        parts.push("Shift".into());
    }
    if h.modifiers & MOD_WIN != 0 {
        parts.push("Win".into());
    }
    parts.push(name_from_vk(h.vk).unwrap_or_else(|| format!("0x{:X}", h.vk)));
    parts.join("+")
}

/// Map an egui key (its `Debug` name, e.g. "Num1", "ArrowUp", "F10") to our canonical name.
pub fn canonical_from_egui(dbg: &str) -> Option<String> {
    let name = if let Some(d) = dbg.strip_prefix("Num").filter(|d| d.len() == 1) {
        d.to_string()
    } else if let Some(d) = dbg.strip_prefix("Arrow") {
        d.to_string()
    } else {
        match dbg {
            "Plus" | "Equals" => "Equals".to_string(),
            other => other.to_string(),
        }
    };
    vk_from_name(&name).and_then(name_from_vk)
}

/// A global hotkey without a modifier would hijack normal typing; only function-style
/// keys are allowed on their own.
pub fn is_acceptable(h: Hotkey) -> bool {
    h.modifiers != 0 || (0x70..=0x87).contains(&h.vk) || h.vk == 0x13 || h.vk == 0x2C || h.vk == 0x91
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_format_roundtrip() {
        let h = parse("Ctrl+Shift+F10").unwrap();
        assert_eq!(h, Hotkey { modifiers: MOD_CONTROL | MOD_SHIFT, vk: 0x79 });
        assert_eq!(format(h), "Ctrl+Shift+F10");
        assert_eq!(format(parse("alt+r").unwrap()), "Alt+R");
        assert_eq!(parse("Ctrl+Alt+PageUp").unwrap().vk, 0x21);
        assert_eq!(format(parse("Win+1").unwrap()), "Win+1");
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse("Ctrl+").is_none());
        assert!(parse("Ctrl+A+B").is_none());
        assert!(parse("Ctrl+Banana").is_none());
        assert!(parse("").is_none());
    }

    #[test]
    fn egui_names() {
        assert_eq!(canonical_from_egui("F10").as_deref(), Some("F10"));
        assert_eq!(canonical_from_egui("Num5").as_deref(), Some("5"));
        assert_eq!(canonical_from_egui("ArrowUp").as_deref(), Some("Up"));
        assert_eq!(canonical_from_egui("R").as_deref(), Some("R"));
        assert_eq!(canonical_from_egui("Escape"), None);
    }

    #[test]
    fn bare_keys() {
        assert!(!is_acceptable(parse("A").unwrap()));
        assert!(is_acceptable(parse("F9").unwrap()));
        assert!(is_acceptable(parse("Ctrl+A").unwrap()));
    }
}
