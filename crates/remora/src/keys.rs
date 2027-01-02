//! Turns key presses into the bytes a terminal program expects.

use winit::event::KeyEvent;

use crate::board::Cmd;
use winit::keyboard::{Key, ModifiersState, NamedKey};

/// Bytes for a wheel turn of `lines` (positive: back in time) over `cell` (row, column),
/// or `None` when the view should scroll its own scrollback. A program that asks for the
/// mouse (Claude Code's fullscreen view, vim, less) gets wheel events; a program on the
/// alternate screen without the mouse gets arrow keys, as xterm does. That screen has no
/// scrollback to scroll.
pub fn wheel(screen: &vt100::Screen, lines: i32, cell: (u16, u16)) -> Option<Vec<u8>> {
    use vt100::{MouseProtocolEncoding, MouseProtocolMode};
    if lines == 0 {
        return None;
    }
    let up = lines > 0;
    if screen.mouse_protocol_mode() != MouseProtocolMode::None {
        // One event for each notch: the caller counts three lines a notch.
        let notches = (lines.unsigned_abs() as usize).div_ceil(3);
        let button = if up { 64u32 } else { 65 };
        let (row, col) = (cell.0 as u32 + 1, cell.1 as u32 + 1);
        let event = match screen.mouse_protocol_encoding() {
            MouseProtocolEncoding::Sgr => format!("\x1b[<{button};{col};{row}M").into_bytes(),
            MouseProtocolEncoding::Utf8 => {
                let c = |v: u32| char::from_u32(32 + v).unwrap_or(' ');
                format!("\x1b[M{}{}{}", c(button), c(col), c(row)).into_bytes()
            }
            MouseProtocolEncoding::Default => {
                let b = |v: u32| (32 + v).min(255) as u8;
                vec![0x1b, b'[', b'M', b(button), b(col), b(row)]
            }
        };
        return Some(event.repeat(notches));
    }
    if screen.alternate_screen() {
        let c = if up { 'A' } else { 'B' };
        let arrow = if screen.application_cursor() {
            format!("\x1bO{c}")
        } else {
            format!("\x1b[{c}")
        };
        return Some(arrow.repeat(lines.unsigned_abs() as usize).into_bytes());
    }
    None
}

/// Bytes for one key press, or `None` when the key sends nothing (a bare modifier, say).
pub fn encode(ev: &KeyEvent, mods: ModifiersState, app_cursor: bool) -> Option<Vec<u8>> {
    let ctrl = mods.control_key();
    let alt = mods.alt_key();
    // AltGr arrives as Ctrl+Alt on Windows; then the typed text is what counts.
    let altgr = ctrl && alt;

    if let Key::Named(named) = &ev.logical_key {
        return named_key(*named, mods, app_cursor).map(String::into_bytes);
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

/// The command a key means in the overview.
/// What a key means while the line is open: text, and the few keys that end or steer it.
/// A key in an open line. Shift+Tab picks where a new worktree comes off from.
pub fn line_cmd(key: &Key, shift: bool) -> Cmd {
    match key {
        Key::Named(NamedKey::Tab) if shift => Cmd::Base,
        Key::Named(NamedKey::Enter) => Cmd::Open,
        Key::Named(NamedKey::Escape) => Cmd::Cancel,
        Key::Named(NamedKey::Backspace) => Cmd::Erase,
        Key::Named(NamedKey::ArrowUp) => Cmd::Up,
        Key::Named(NamedKey::ArrowDown | NamedKey::Tab) => Cmd::Down,
        // A page of a long list: the plan to remove a worktree.
        Key::Named(NamedKey::PageUp) => Cmd::Scroll(1),
        Key::Named(NamedKey::PageDown) => Cmd::Scroll(-1),
        Key::Named(NamedKey::Space) => Cmd::Char(' '),
        Key::Character(s) => s.chars().next().map_or(Cmd::Other, Cmd::Char),
        _ => Cmd::Other,
    }
}

/// The letters that mean the same everywhere: alone on the board, with Ctrl+Shift inside
/// a terminal. C and V are not among them: with Ctrl+Shift they copy and paste.
pub fn letter_cmd(letter: &str) -> Option<Cmd> {
    Some(match letter.to_lowercase().as_str() {
        "h" => Cmd::Toggle,
        "j" => Cmd::Next,
        "f" => Cmd::Find,
        "b" => Cmd::Back,
        "l" => Cmd::Launch,
        "s" => Cmd::Beside,
        "n" => Cmd::New,
        "a" => Cmd::Agent,
        "w" => Cmd::NewWork,
        "t" => Cmd::Thread,
        "r" => Cmd::Pr,
        "x" => Cmd::Close,
        "d" => Cmd::Split,
        "g" => Cmd::Across,
        "z" => Cmd::Alone,
        _ => return None,
    })
}

pub fn overview_cmd(key: &Key, shift: bool) -> Cmd {
    match key {
        // With Shift the arrows move the tile, not the selection.
        Key::Named(NamedKey::ArrowLeft) if shift => Cmd::Move(-1),
        Key::Named(NamedKey::ArrowRight) if shift => Cmd::Move(1),
        // Up and down move the band of the worktree.
        Key::Named(NamedKey::ArrowUp) if shift => Cmd::MoveBand(-1),
        Key::Named(NamedKey::ArrowDown) if shift => Cmd::MoveBand(1),
        Key::Named(NamedKey::Enter | NamedKey::Space | NamedKey::Escape) => Cmd::Open,
        Key::Named(NamedKey::Tab) => Cmd::Next,
        Key::Named(NamedKey::ArrowLeft) => Cmd::Left,
        Key::Named(NamedKey::ArrowRight) => Cmd::Right,
        Key::Named(NamedKey::ArrowUp) => Cmd::Up,
        Key::Named(NamedKey::ArrowDown) => Cmd::Down,
        // Shift+D, never d: removing a worktree is not one letter away from splitting.
        Key::Character(s) if s == "D" => Cmd::Remove,
        // Shift+W: the list of worktrees that could go; w alone makes a new one.
        Key::Character(s) if s == "W" => Cmd::Worktrees,
        // Arrows move; `Tab` and `/` stay as second ways to next waiting and find.
        Key::Character(s) => letter_cmd(s).unwrap_or(match s.to_lowercase().as_str() {
            // Only on the board: they act on the selected tile, or answer a question.
            "/" => Cmd::Find,
            "y" => Cmd::Yes,
            "p" => Cmd::Parent,
            "m" => Cmd::Meter,
            "?" => Cmd::Keys,
            // A number for the selected terminal: the next key says which (#185).
            "k" => Cmd::Number,
            d if d.len() == 1 && d.as_bytes()[0].is_ascii_digit() => {
                Cmd::Jump((d.as_bytes()[0] - b'0') as usize)
            }
            _ => Cmd::Other,
        }),
        _ => Cmd::Other,
    }
}

/// The commands that work in both modes, in the window and in a browser: Ctrl+Shift and
/// the letter that does the same on the board (`letter_cmd`). A browser keeps Ctrl+Tab
/// for itself, so Ctrl+Shift+H does the same.
pub fn global_cmd(ev: &KeyEvent, mods: ModifiersState) -> Option<Cmd> {
    let ctrl = mods.control_key();
    let ctrl_shift = ctrl && mods.shift_key();
    match &ev.logical_key {
        Key::Named(NamedKey::Tab) if ctrl => Some(Cmd::Toggle),
        Key::Named(NamedKey::PageUp) if mods.shift_key() => Some(Cmd::Scroll(1)),
        Key::Named(NamedKey::PageDown) if mods.shift_key() => Some(Cmd::Scroll(-1)),
        // With Shift held a digit key gives another character, so go by the key itself.
        Key::Character(s) if ctrl_shift => {
            letter_cmd(s).or_else(|| digit(ev.physical_key).map(Cmd::Jump))
        }
        Key::Named(NamedKey::ArrowLeft) if ctrl_shift => Some(Cmd::Sibling(-1)),
        Key::Named(NamedKey::ArrowRight) if ctrl_shift => Some(Cmd::Sibling(1)),
        Key::Named(NamedKey::ArrowUp) if ctrl_shift => Some(Cmd::Work(-1)),
        Key::Named(NamedKey::ArrowDown) if ctrl_shift => Some(Cmd::Work(1)),
        // With Shift held a digit key gives another character, so go by the key itself.
        _ if ctrl_shift => digit(ev.physical_key).map(Cmd::Jump),
        _ => None,
    }
}

/// A modifier alone: not yet a key of its own, so it answers no question.
pub fn is_modifier(key: &Key) -> bool {
    matches!(
        key,
        Key::Named(
            NamedKey::Shift
                | NamedKey::Control
                | NamedKey::Alt
                | NamedKey::AltGraph
                | NamedKey::Super
                | NamedKey::Meta
                | NamedKey::Hyper
                | NamedKey::CapsLock
                | NamedKey::NumLock
                | NamedKey::Fn
        )
    )
}

/// What a key means while a question waits for it (`Ui::asking`): it answers, and
/// nothing else acts on it, in a terminal neither. With Ctrl+Shift a digit goes by its
/// key, as everywhere.
pub fn answer_cmd(ev: &KeyEvent, mods: ModifiersState) -> Cmd {
    global_cmd(ev, mods).unwrap_or_else(|| overview_cmd(&ev.logical_key, mods.shift_key()))
}

/// `Ctrl+;` starts dictation in the browser view (#144): a key no browser and no view of
/// remora takes. On layouts where `;` needs Shift, the key where it sits on US keyboards
/// does the same.
pub fn dictation_start(ev: &KeyEvent, mods: ModifiersState) -> bool {
    use winit::keyboard::{KeyCode, PhysicalKey};
    let semicolon = matches!(&ev.logical_key, Key::Character(s) if s == ";")
        || ev.physical_key == PhysicalKey::Code(KeyCode::Semicolon);
    mods.control_key() && !mods.alt_key() && semicolon
}

/// What a key does while the browser view takes dictation, by the browser's name for it
/// (`KeyboardEvent.key`). The hidden field that takes the words has the keys then, not
/// the canvas (#144).
#[derive(Debug, PartialEq)]
pub enum Dictating {
    /// The field's: text, a bare modifier, a key the input method is using, or a chord
    /// with Cmd or Win (the system's own: `Win+H` starts its dictation).
    Keep,
    /// Ends dictation and does nothing else: `Esc`, and `Ctrl+;` again.
    Stop,
    /// Ends dictation, then goes to the terminal as it would have: `Enter`, the arrows,
    /// `Backspace`, a `Ctrl` or `Alt` chord. Dictated text never submits by itself.
    StopAndPass,
}

pub fn dictating(key: &str, ctrl: bool, alt: bool, meta: bool, composing: bool) -> Dictating {
    const KEEP: [&str; 15] = [
        "Process",
        "Unidentified",
        "Dead",
        "Shift",
        "Control",
        "Alt",
        "AltGraph",
        "Meta",
        "OS",
        "Super",
        "Hyper",
        "Fn",
        "FnLock",
        "CapsLock",
        "NumLock",
    ];
    let one = key.chars().count() == 1;
    if composing || KEEP.contains(&key) {
        return Dictating::Keep;
    }
    if key == "Escape" || (ctrl && !alt && key == ";") {
        return Dictating::Stop;
    }
    // AltGr arrives as Ctrl+Alt on Windows; then it is text.
    if one && ctrl && alt {
        return Dictating::Keep;
    }
    if ctrl || alt {
        return Dictating::StopAndPass;
    }
    if meta || one {
        return Dictating::Keep;
    }
    Dictating::StopAndPass
}

/// The number on a digit key of the top row, 0 to 9.
fn digit(key: winit::keyboard::PhysicalKey) -> Option<usize> {
    use winit::keyboard::{KeyCode, PhysicalKey};
    let PhysicalKey::Code(code) = key else {
        return None;
    };
    let keys = [
        KeyCode::Digit0,
        KeyCode::Digit1,
        KeyCode::Digit2,
        KeyCode::Digit3,
        KeyCode::Digit4,
        KeyCode::Digit5,
        KeyCode::Digit6,
        KeyCode::Digit7,
        KeyCode::Digit8,
        KeyCode::Digit9,
    ];
    keys.iter().position(|k| *k == code)
}

/// What a named key (Enter, arrows, F-keys and the like) sends to the program.
fn named_key(named: NamedKey, mods: ModifiersState, app_cursor: bool) -> Option<String> {
    let ctrl = mods.control_key();
    let alt = mods.alt_key();
    let shift = mods.shift_key();
    let arrow = |c: char| {
        if app_cursor {
            format!("\x1bO{c}")
        } else {
            format!("\x1b[{c}")
        }
    };
    Some(match named {
        NamedKey::Enter if shift || alt => "\x1b\r".into(),
        NamedKey::Enter => "\r".into(),
        NamedKey::Backspace if ctrl => "\x17".into(),
        // Option (Alt) works on words, as macOS terminals and readline expect (#129).
        NamedKey::Backspace if alt => "\x1b\x7f".into(),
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
        NamedKey::ArrowRight if alt => "\x1bf".into(),
        NamedKey::ArrowLeft if alt => "\x1bb".into(),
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
    })
}

#[cfg(test)]
mod tests {
    use super::{named_key, wheel};
    use winit::keyboard::{ModifiersState, NamedKey};

    #[test]
    fn every_digit_key_goes_by_the_key_itself_zero_too() {
        use super::{digit, is_modifier, overview_cmd};
        use crate::board::Cmd;
        use winit::keyboard::{Key, KeyCode, PhysicalKey};
        // With Ctrl+Shift a digit key gives another character ("=" for 0 on a German
        // keyboard), so the number comes from the key (#185).
        assert_eq!(digit(PhysicalKey::Code(KeyCode::Digit0)), Some(0));
        assert_eq!(digit(PhysicalKey::Code(KeyCode::Digit1)), Some(1));
        assert_eq!(digit(PhysicalKey::Code(KeyCode::Digit9)), Some(9));
        assert_eq!(digit(PhysicalKey::Code(KeyCode::Numpad0)), None);
        assert_eq!(digit(PhysicalKey::Code(KeyCode::KeyK)), None);
        for d in 0..=9 {
            let key = Key::Character(d.to_string().as_str().into());
            assert_eq!(overview_cmd(&key, false), Cmd::Jump(d));
        }
        assert_eq!(
            overview_cmd(&Key::Character("k".into()), false),
            Cmd::Number
        );
        // A modifier alone answers no question: Ctrl+Shift+3 is one key, not three.
        assert!(is_modifier(&Key::Named(NamedKey::Shift)));
        assert!(is_modifier(&Key::Named(NamedKey::Control)));
        assert!(!is_modifier(&Key::Named(NamedKey::Escape)));
        assert!(!is_modifier(&Key::Character("3".into())));
    }

    #[test]
    fn shift_d_plans_a_removal_and_d_still_splits() {
        use super::{overview_cmd, Cmd};
        use winit::keyboard::Key;
        let key = |s: &str| overview_cmd(&Key::Character(s.into()), s != s.to_lowercase());
        assert_eq!(key("D"), Cmd::Remove);
        assert_eq!(key("W"), Cmd::Worktrees);
        assert_eq!(key("w"), Cmd::NewWork);
        assert_eq!(key("d"), Cmd::Split);
    }

    #[test]
    fn option_with_backspace_or_an_arrow_works_on_words() {
        let alt = ModifiersState::ALT;
        let key = |k, m| named_key(k, m, false).unwrap();
        assert_eq!(key(NamedKey::Backspace, alt), "\x1b\x7f");
        assert_eq!(key(NamedKey::ArrowLeft, alt), "\x1bb");
        assert_eq!(key(NamedKey::ArrowRight, alt), "\x1bf");
        // In application cursor mode too: a word is a word.
        assert_eq!(named_key(NamedKey::ArrowLeft, alt, true).unwrap(), "\x1bb");
        // Without Option they stay one character, and Ctrl keeps its own.
        let none = ModifiersState::empty();
        assert_eq!(key(NamedKey::Backspace, none), "\x7f");
        assert_eq!(key(NamedKey::ArrowLeft, none), "\x1b[D");
        assert_eq!(key(NamedKey::Backspace, ModifiersState::CONTROL), "\x17");
        assert_eq!(
            key(NamedKey::ArrowRight, ModifiersState::CONTROL),
            "\x1b[1;5C"
        );
    }

    #[test]
    fn while_dictating_text_stays_esc_stops_and_other_keys_stop_and_go_on() {
        use super::{dictating, Dictating::*};
        let plain = |key| dictating(key, false, false, false, false);
        let ctrl = |key| dictating(key, true, false, false, false);
        // Text and bare modifiers stay with the field, as does whatever the input
        // method is putting together.
        assert_eq!(plain("a"), Keep);
        assert_eq!(plain(" "), Keep);
        assert_eq!(plain("é"), Keep);
        assert_eq!(plain("Shift"), Keep);
        assert_eq!(ctrl("Control"), Keep);
        assert_eq!(plain("Process"), Keep);
        assert_eq!(dictating("Enter", false, false, false, true), Keep);
        // The system's own chords: Win+H starts its dictation.
        assert_eq!(dictating("h", false, false, true, false), Keep);
        assert_eq!(dictating("Meta", false, false, true, false), Keep);
        // AltGr is Ctrl+Alt on Windows: text.
        assert_eq!(dictating("@", true, true, false, false), Keep);
        // Esc and the start key again only stop.
        assert_eq!(plain("Escape"), Stop);
        assert_eq!(ctrl(";"), Stop);
        // The rest stops, then goes to the terminal: Enter is the user's own.
        for key in [
            "Enter",
            "ArrowUp",
            "ArrowLeft",
            "Backspace",
            "Tab",
            "F5",
            "PageUp",
        ] {
            assert_eq!(plain(key), StopAndPass, "{key}");
        }
        assert_eq!(ctrl("c"), StopAndPass);
        assert_eq!(ctrl("ArrowRight"), StopAndPass);
        assert_eq!(dictating("b", false, true, false, false), StopAndPass);
    }

    fn screen(setup: &[u8]) -> vt100::Parser {
        let n = |v| std::num::NonZeroU16::new(v).unwrap();
        let mut p = vt100::Parser::new(n(10), n(20), 100);
        p.process(setup);
        p
    }

    #[test]
    fn wheel_scrolls_the_scrollback_of_a_plain_screen() {
        let p = screen(b"");
        assert_eq!(wheel(p.screen(), 3, (0, 0)), None);
    }

    #[test]
    fn wheel_goes_to_a_program_that_asks_for_the_mouse() {
        // SGR reporting, as Claude Code's fullscreen view asks for it.
        let p = screen(b"\x1b[?1049h\x1b[?1000h\x1b[?1006h");
        let up = wheel(p.screen(), 6, (2, 4)).unwrap();
        assert_eq!(up, b"\x1b[<64;5;3M\x1b[<64;5;3M");
        let down = wheel(p.screen(), -1, (0, 0)).unwrap();
        assert_eq!(down, b"\x1b[<65;1;1M");
    }

    #[test]
    fn wheel_uses_the_old_mouse_encoding_without_sgr() {
        let p = screen(b"\x1b[?1000h");
        assert_eq!(wheel(p.screen(), 3, (0, 0)).unwrap(), b"\x1b[M`!!");
    }

    #[test]
    fn wheel_sends_arrows_on_an_alternate_screen_without_the_mouse() {
        let p = screen(b"\x1b[?1049h");
        assert_eq!(wheel(p.screen(), 2, (0, 0)).unwrap(), b"\x1b[A\x1b[A");
        let p = screen(b"\x1b[?1049h\x1b[?1h");
        assert_eq!(wheel(p.screen(), -1, (0, 0)).unwrap(), b"\x1bOB");
    }
}
