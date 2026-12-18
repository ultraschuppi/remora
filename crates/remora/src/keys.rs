//! Turns key presses into the bytes a terminal program expects.

use winit::event::KeyEvent;
use winit::keyboard::{Key, ModifiersState, NamedKey};

/// Bytes for one key press, or `None` when the key sends nothing (a bare modifier, say).
pub fn encode(ev: &KeyEvent, mods: ModifiersState, app_cursor: bool) -> Option<Vec<u8>> {
    let ctrl = mods.control_key();
    let alt = mods.alt_key();
    let shift = mods.shift_key();
    // AltGr arrives as Ctrl+Alt on Windows; then the typed text is what counts.
    let altgr = ctrl && alt;

    if let Key::Named(named) = &ev.logical_key {
        let arrow = |c: char| {
            if app_cursor {
                format!("\x1bO{c}")
            } else {
                format!("\x1b[{c}")
            }
        };
        let s: String = match named {
            NamedKey::Enter if shift || alt => "\x1b\r".into(),
            NamedKey::Enter => "\r".into(),
            NamedKey::Backspace if ctrl => "\x17".into(),
            NamedKey::Backspace => "\x7f".into(),
            NamedKey::Tab if shift => "\x1b[Z".into(),
            NamedKey::Tab => "\t".into(),
            NamedKey::Escape => "\x1b".into(),
            NamedKey::Space if ctrl && !alt => "\0".into(),
            NamedKey::Space => " ".into(),
            NamedKey::ArrowUp => arrow('A'),
            NamedKey::ArrowDown => arrow('B'),
            NamedKey::ArrowRight if ctrl => "\x1b[1;5C".into(),
            NamedKey::ArrowLeft if ctrl => "\x1b[1;5D".into(),
            NamedKey::ArrowRight => arrow('C'),
            NamedKey::ArrowLeft => arrow('D'),
            NamedKey::Home => "\x1b[H".into(),
            NamedKey::End => "\x1b[F".into(),
            NamedKey::PageUp => "\x1b[5~".into(),
            NamedKey::PageDown => "\x1b[6~".into(),
            NamedKey::Insert => "\x1b[2~".into(),
            NamedKey::Delete => "\x1b[3~".into(),
            NamedKey::F1 => "\x1bOP".into(),
            NamedKey::F2 => "\x1bOQ".into(),
            NamedKey::F3 => "\x1bOR".into(),
            NamedKey::F4 => "\x1bOS".into(),
            NamedKey::F5 => "\x1b[15~".into(),
            NamedKey::F6 => "\x1b[17~".into(),
            NamedKey::F7 => "\x1b[18~".into(),
            NamedKey::F8 => "\x1b[19~".into(),
            NamedKey::F9 => "\x1b[20~".into(),
            NamedKey::F10 => "\x1b[21~".into(),
            NamedKey::F11 => "\x1b[23~".into(),
            NamedKey::F12 => "\x1b[24~".into(),
            _ => return None,
        };
        return Some(s.into_bytes());
    }

    if ctrl && !altgr {
        if let Key::Character(s) = &ev.logical_key {
            let c = s.chars().next()?.to_ascii_lowercase();
            let code = match c {
                'a'..='z' => c as u8 - b'a' + 1,
                '[' => 0x1b,
                '\\' => 0x1c,
                ']' => 0x1d,
                '^' | '6' => 0x1e,
                '_' | '-' => 0x1f,
                '@' | '2' => 0x00,
                _ => return None,
            };
            return Some(vec![code]);
        }
        return None;
    }

    let text = ev.text.as_ref()?;
    if text.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    if alt && !altgr {
        out.push(0x1b);
    }
    out.extend_from_slice(text.as_bytes());
    Some(out)
}
