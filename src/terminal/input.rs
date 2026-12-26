//! Keyboard & paste encoder converting `winit` key events into VT100/xterm escape sequences.

use alacritty_terminal::term::TermMode;
use winit::event::KeyEvent;
use winit::keyboard::{Key, ModifiersState, NamedKey, SmolStr};

/// The parts of a `winit::event::KeyEvent` that matter here. Only winit can make a whole one.
#[derive(Debug, Clone)]
pub struct KeyPress {
    pub logical_key: Key,
    pub text: Option<SmolStr>,
}

impl From<KeyEvent> for KeyPress {
    fn from(event: KeyEvent) -> Self {
        Self {
            logical_key: event.logical_key,
            text: event.text,
        }
    }
}

/// Encode a pressed key into bytes to send to the PTY.
pub fn encode_key(event: &KeyPress, mods: ModifiersState, mode: TermMode) -> Option<Vec<u8>> {
    let ctrl = mods.control_key();
    let alt = mods.alt_key();
    let shift = mods.shift_key();
    let app_cursor = mode.contains(TermMode::APP_CURSOR);

    let xterm_mod = xterm_modifier_code(shift, alt, ctrl);

    match &event.logical_key {
        Key::Named(named) => match named {
            NamedKey::Enter => {
                if alt {
                    Some(b"\x1b\r".to_vec())
                } else {
                    Some(b"\r".to_vec())
                }
            }
            NamedKey::Tab => {
                if shift {
                    Some(b"\x1b[Z".to_vec())
                } else {
                    Some(b"\t".to_vec())
                }
            }
            NamedKey::Backspace => {
                if ctrl {
                    Some(vec![0x08])
                } else if alt {
                    Some(b"\x1b\x7f".to_vec())
                } else {
                    Some(vec![0x7f])
                }
            }
            NamedKey::Escape => Some(vec![0x1b]),
            NamedKey::Space => {
                if ctrl {
                    Some(vec![0x00])
                } else if alt {
                    Some(b"\x1b ".to_vec())
                } else {
                    Some(b" ".to_vec())
                }
            }
            NamedKey::ArrowUp => Some(cursor_key(b'A', app_cursor, xterm_mod)),
            NamedKey::ArrowDown => Some(cursor_key(b'B', app_cursor, xterm_mod)),
            NamedKey::ArrowRight => Some(cursor_key(b'C', app_cursor, xterm_mod)),
            NamedKey::ArrowLeft => Some(cursor_key(b'D', app_cursor, xterm_mod)),
            NamedKey::Home => Some(cursor_key(b'H', app_cursor, xterm_mod)),
            NamedKey::End => Some(cursor_key(b'F', app_cursor, xterm_mod)),
            NamedKey::Insert => Some(tilde_key(2, xterm_mod)),
            NamedKey::Delete => Some(tilde_key(3, xterm_mod)),
            NamedKey::PageUp => Some(tilde_key(5, xterm_mod)),
            NamedKey::PageDown => Some(tilde_key(6, xterm_mod)),
            NamedKey::F1 => Some(ss3_or_csi_f(b'P', xterm_mod)),
            NamedKey::F2 => Some(ss3_or_csi_f(b'Q', xterm_mod)),
            NamedKey::F3 => Some(ss3_or_csi_f(b'R', xterm_mod)),
            NamedKey::F4 => Some(ss3_or_csi_f(b'S', xterm_mod)),
            NamedKey::F5 => Some(tilde_key(15, xterm_mod)),
            NamedKey::F6 => Some(tilde_key(17, xterm_mod)),
            NamedKey::F7 => Some(tilde_key(18, xterm_mod)),
            NamedKey::F8 => Some(tilde_key(19, xterm_mod)),
            NamedKey::F9 => Some(tilde_key(20, xterm_mod)),
            NamedKey::F10 => Some(tilde_key(21, xterm_mod)),
            NamedKey::F11 => Some(tilde_key(23, xterm_mod)),
            NamedKey::F12 => Some(tilde_key(24, xterm_mod)),
            _ => None,
        },
        Key::Character(s) => {
            // On Windows international keyboards, AltGr arrives as Control+Alt paired with a
            // printable character in `event.text` (e.g. `@`, `{`, `}`, `\`, `|`, `~`).
            let printable_text = event
                .text
                .as_deref()
                .filter(|t| !t.is_empty() && t.chars().all(|c| !c.is_control()));
            if ctrl && alt {
                if let Some(txt) = printable_text {
                    return Some(txt.as_bytes().to_vec());
                }
                let first = s.chars().next()?;
                let byte = ctrl_char_to_byte(first)?;
                Some(vec![0x1b, byte])
            } else if ctrl {
                let first = s.chars().next()?;
                let byte = ctrl_char_to_byte(first)?;
                Some(vec![byte])
            } else if alt {
                let mut out = Vec::with_capacity(1 + s.len());
                out.push(0x1b);
                out.extend_from_slice(s.as_bytes());
                Some(out)
            } else {
                let txt = event.text.as_deref().unwrap_or(s.as_str());
                if txt.is_empty() {
                    None
                } else {
                    Some(txt.as_bytes().to_vec())
                }
            }
        }
        _ => event
            .text
            .as_deref()
            .filter(|t| !t.is_empty())
            .map(|t| t.as_bytes().to_vec()),
    }
}

/// Encode pasted clipboard/palette text respecting bracketed paste mode.
///
/// Iteratively strips nested 7-bit (`ESC[201~` / `ESC[200~`) and 8-bit C1 (`\u{009b}201~` /
/// `\u{009b}200~`) bracketed-paste markers to a fixed point, then drops every control character
/// but tab and line end. So pasted text can't inject escapes or end a bracketed paste early:
/// the terminal driver acts on Ctrl+C inside one too, and the shell would run what follows.
/// The rarer marks for a new line or page leave a space, so that no two words become one.
pub fn encode_paste(text: &str, mode: TermMode) -> Vec<u8> {
    let mut cleaned = text.replace("\r\n", "\r").replace('\n', "\r");
    loop {
        let next = cleaned
            .replace("\x1b[201~", "")
            .replace("\x1b[200~", "")
            .replace("\u{009b}201~", "")
            .replace("\u{009b}200~", "");
        if next.len() == cleaned.len() {
            cleaned = next;
            break;
        }
        cleaned = next;
    }
    let safe: String = cleaned
        .chars()
        .map(|c| {
            if matches!(c, '\u{b}' | '\u{c}' | '\u{85}') {
                ' '
            } else {
                c
            }
        })
        .filter(|&c| !c.is_control() || matches!(c, '\t' | '\r'))
        .collect();

    if mode.contains(TermMode::BRACKETED_PASTE) {
        let mut out = Vec::with_capacity(safe.len() + 12);
        out.extend_from_slice(b"\x1b[200~");
        out.extend_from_slice(safe.as_bytes());
        out.extend_from_slice(b"\x1b[201~");
        out
    } else {
        safe.into_bytes()
    }
}

/// Encode an SGR (1006) or legacy X10 mouse event when the terminal app enabled mouse reporting.
pub fn encode_mouse_event(
    mode: TermMode,
    button_code: u8,
    col_zero_based: usize,
    row_zero_based: usize,
    pressed: bool,
) -> Option<Vec<u8>> {
    if !mode.intersects(TermMode::MOUSE_MODE) {
        return None;
    }
    let col = col_zero_based.saturating_add(1);
    let row = row_zero_based.saturating_add(1);
    if mode.contains(TermMode::SGR_MOUSE) {
        let suffix = if pressed { 'M' } else { 'm' };
        Some(format!("\x1b[<{button_code};{col};{row}{suffix}").into_bytes())
    } else if pressed && col <= 223 && row <= 223 {
        Some(vec![
            0x1b,
            b'[',
            b'M',
            button_code.saturating_add(32),
            (col as u8).saturating_add(32),
            (row as u8).saturating_add(32),
        ])
    } else {
        None
    }
}

/// Encode vertical wheel scrolling inside alternate-screen applications (`vim`, `less`, `man`)
/// when mouse reporting is not enabled.
pub fn encode_alt_scroll(delta_lines: i32, mode: TermMode) -> Vec<u8> {
    let app_cursor = mode.contains(TermMode::APP_CURSOR);
    let seq: &[u8] = if delta_lines > 0 {
        if app_cursor {
            b"\x1bOA"
        } else {
            b"\x1b[A"
        }
    } else if app_cursor {
        b"\x1bOB"
    } else {
        b"\x1b[B"
    };
    let count = delta_lines.unsigned_abs().min(10) as usize;
    let mut out = Vec::with_capacity(seq.len() * count);
    for _ in 0..count {
        out.extend_from_slice(seq);
    }
    out
}

fn xterm_modifier_code(shift: bool, alt: bool, ctrl: bool) -> Option<u8> {
    let mut code = 1u8;
    if shift {
        code += 1;
    }
    if alt {
        code += 2;
    }
    if ctrl {
        code += 4;
    }
    if code > 1 {
        Some(code)
    } else {
        None
    }
}

fn cursor_key(final_byte: u8, app_cursor: bool, modifier: Option<u8>) -> Vec<u8> {
    if let Some(m) = modifier {
        format!("\x1b[1;{m}{}", final_byte as char).into_bytes()
    } else if app_cursor {
        vec![0x1b, b'O', final_byte]
    } else {
        vec![0x1b, b'[', final_byte]
    }
}

fn ss3_or_csi_f(final_byte: u8, modifier: Option<u8>) -> Vec<u8> {
    if let Some(m) = modifier {
        format!("\x1b[1;{m}{}", final_byte as char).into_bytes()
    } else {
        vec![0x1b, b'O', final_byte]
    }
}

fn tilde_key(num: u8, modifier: Option<u8>) -> Vec<u8> {
    if let Some(m) = modifier {
        format!("\x1b[{num};{m}~").into_bytes()
    } else {
        format!("\x1b[{num}~").into_bytes()
    }
}

fn ctrl_char_to_byte(c: char) -> Option<u8> {
    match c {
        'a'..='z' => Some((c as u8) - b'a' + 1),
        'A'..='Z' => Some((c as u8) - b'A' + 1),
        '@' | '`' | ' ' => Some(0x00),
        '[' => Some(0x1b),
        '\\' => Some(0x1c),
        ']' => Some(0x1d),
        '^' | '6' => Some(0x1e),
        '_' | '/' | '-' => Some(0x1f),
        '?' => Some(0x7f),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bracketed_paste_wraps_and_sanitizes() {
        let bytes = encode_paste("echo hi\n\x1b[201~evil", TermMode::BRACKETED_PASTE);
        assert_eq!(bytes, b"\x1b[200~echo hi\revil\x1b[201~");

        // Nested bypass attempt and 8-bit C1 CSI marker must be completely neutralized.
        let nested = encode_paste(
            "x\x1b[20\x1b[201~1~; echo BENIGN\n\u{009b}201~ok",
            TermMode::BRACKETED_PASTE,
        );
        let body = &nested[6..nested.len() - 6];
        assert!(!body.windows(6).any(|w| w == b"\x1b[201~"));
        assert!(!body.contains(&0x1b));
        assert!(!String::from_utf8_lossy(body).contains('\u{009b}'));
    }

    #[test]
    fn pasted_control_characters_never_reach_the_shell() {
        let evil =
            "ls\x03rm -rf x\n\x04\x15\x1a\x1c\x7f\x08\0\u{9d}end one\u{b}two\u{c}three\u{85}four";
        for mode in [TermMode::NONE, TermMode::BRACKETED_PASTE] {
            let bytes = encode_paste(evil, mode);
            let text = String::from_utf8(bytes).unwrap();
            let body = text
                .strip_prefix("\x1b[200~")
                .and_then(|t| t.strip_suffix("\x1b[201~"))
                .unwrap_or(&text);
            assert_eq!(body, "lsrm -rf x\rend one two three four", "{mode:?}");
        }
    }

    #[test]
    fn a_paste_keeps_its_text_tabs_and_line_ends() {
        let text = "a\tb\r\nc\nd\re \u{e9}\u{6f22}\u{1f600}";
        let sent = "a\tb\rc\rd\re \u{e9}\u{6f22}\u{1f600}";
        assert_eq!(encode_paste(text, TermMode::NONE), sent.as_bytes());
        let wrapped = format!("\x1b[200~{sent}\x1b[201~");
        assert_eq!(
            encode_paste(text, TermMode::BRACKETED_PASTE),
            wrapped.as_bytes()
        );
        assert_eq!(encode_paste("", TermMode::NONE), b"");
    }

    fn named(key: NamedKey, mods: ModifiersState, mode: TermMode) -> String {
        let press = KeyPress {
            logical_key: Key::Named(key),
            text: None,
        };
        String::from_utf8(encode_key(&press, mods, mode).unwrap_or_default()).unwrap()
    }

    fn typed(key: &str, text: Option<&str>, mods: ModifiersState) -> Option<Vec<u8>> {
        let press = KeyPress {
            logical_key: Key::Character(key.into()),
            text: text.map(Into::into),
        };
        encode_key(&press, mods, TermMode::NONE)
    }

    const NO_MODS: ModifiersState = ModifiersState::empty();
    const SHIFT: ModifiersState = ModifiersState::SHIFT;
    const CTRL: ModifiersState = ModifiersState::CONTROL;
    const ALT: ModifiersState = ModifiersState::ALT;

    /// The sequences xterm sends, which terminfo and shell key bindings expect.
    #[test]
    fn named_keys_send_the_xterm_sequences() {
        for (key, plain, with_shift, with_ctrl) in [
            (NamedKey::ArrowUp, "\x1b[A", "\x1b[1;2A", "\x1b[1;5A"),
            (NamedKey::ArrowDown, "\x1b[B", "\x1b[1;2B", "\x1b[1;5B"),
            (NamedKey::ArrowRight, "\x1b[C", "\x1b[1;2C", "\x1b[1;5C"),
            (NamedKey::ArrowLeft, "\x1b[D", "\x1b[1;2D", "\x1b[1;5D"),
            (NamedKey::Home, "\x1b[H", "\x1b[1;2H", "\x1b[1;5H"),
            (NamedKey::End, "\x1b[F", "\x1b[1;2F", "\x1b[1;5F"),
            (NamedKey::Insert, "\x1b[2~", "\x1b[2;2~", "\x1b[2;5~"),
            (NamedKey::Delete, "\x1b[3~", "\x1b[3;2~", "\x1b[3;5~"),
            (NamedKey::PageUp, "\x1b[5~", "\x1b[5;2~", "\x1b[5;5~"),
            (NamedKey::PageDown, "\x1b[6~", "\x1b[6;2~", "\x1b[6;5~"),
            (NamedKey::F1, "\x1bOP", "\x1b[1;2P", "\x1b[1;5P"),
            (NamedKey::F2, "\x1bOQ", "\x1b[1;2Q", "\x1b[1;5Q"),
            (NamedKey::F3, "\x1bOR", "\x1b[1;2R", "\x1b[1;5R"),
            (NamedKey::F4, "\x1bOS", "\x1b[1;2S", "\x1b[1;5S"),
            (NamedKey::F5, "\x1b[15~", "\x1b[15;2~", "\x1b[15;5~"),
            (NamedKey::F6, "\x1b[17~", "\x1b[17;2~", "\x1b[17;5~"),
            (NamedKey::F7, "\x1b[18~", "\x1b[18;2~", "\x1b[18;5~"),
            (NamedKey::F8, "\x1b[19~", "\x1b[19;2~", "\x1b[19;5~"),
            (NamedKey::F9, "\x1b[20~", "\x1b[20;2~", "\x1b[20;5~"),
            (NamedKey::F10, "\x1b[21~", "\x1b[21;2~", "\x1b[21;5~"),
            (NamedKey::F11, "\x1b[23~", "\x1b[23;2~", "\x1b[23;5~"),
            (NamedKey::F12, "\x1b[24~", "\x1b[24;2~", "\x1b[24;5~"),
        ] {
            assert_eq!(named(key, NO_MODS, TermMode::NONE), plain, "{key:?}");
            assert_eq!(named(key, SHIFT, TermMode::NONE), with_shift, "{key:?}");
            assert_eq!(named(key, CTRL, TermMode::NONE), with_ctrl, "{key:?}");
        }
        let all = SHIFT | ALT | CTRL;
        assert_eq!(named(NamedKey::ArrowUp, all, TermMode::NONE), "\x1b[1;8A");
        assert_eq!(named(NamedKey::Delete, ALT, TermMode::NONE), "\x1b[3;3~");
        assert_eq!(named(NamedKey::CapsLock, NO_MODS, TermMode::NONE), "");
    }

    #[test]
    fn full_screen_programs_get_application_cursor_keys() {
        let app = TermMode::APP_CURSOR;
        assert_eq!(named(NamedKey::ArrowUp, NO_MODS, app), "\x1bOA");
        assert_eq!(named(NamedKey::ArrowLeft, NO_MODS, app), "\x1bOD");
        assert_eq!(named(NamedKey::Home, NO_MODS, app), "\x1bOH");
        assert_eq!(named(NamedKey::End, NO_MODS, app), "\x1bOF");
        // A modifier needs the long form in both modes.
        assert_eq!(named(NamedKey::ArrowUp, CTRL, app), "\x1b[1;5A");
        assert_eq!(named(NamedKey::Delete, NO_MODS, app), "\x1b[3~");
    }

    #[test]
    fn editing_keys_follow_their_modifiers() {
        for (key, mods, sent) in [
            (NamedKey::Enter, NO_MODS, "\r"),
            (NamedKey::Enter, ALT, "\x1b\r"),
            (NamedKey::Tab, NO_MODS, "\t"),
            (NamedKey::Tab, SHIFT, "\x1b[Z"),
            (NamedKey::Backspace, NO_MODS, "\x7f"),
            (NamedKey::Backspace, CTRL, "\x08"),
            (NamedKey::Backspace, ALT, "\x1b\x7f"),
            (NamedKey::Escape, NO_MODS, "\x1b"),
            (NamedKey::Space, NO_MODS, " "),
            (NamedKey::Space, CTRL, "\0"),
            (NamedKey::Space, ALT, "\x1b "),
        ] {
            assert_eq!(named(key, mods, TermMode::NONE), sent, "{key:?} {mods:?}");
        }
    }

    #[test]
    fn typed_characters_control_and_alt() {
        let sent = |key, text, mods| typed(key, text, mods).map(|b| String::from_utf8(b).unwrap());
        assert_eq!(sent("a", Some("a"), NO_MODS).as_deref(), Some("a"));
        assert_eq!(sent("A", Some("A"), SHIFT).as_deref(), Some("A"));
        assert_eq!(sent("\u{e9}", None, NO_MODS).as_deref(), Some("\u{e9}"));
        assert_eq!(sent("a", Some(""), NO_MODS), None);
        assert_eq!(sent("b", Some("b"), ALT).as_deref(), Some("\x1bb"));
        for (key, byte) in [
            ("a", 0x01),
            ("Z", 0x1a),
            ("@", 0x00),
            ("[", 0x1b),
            ("\\", 0x1c),
            ("]", 0x1d),
            ("6", 0x1e),
            ("/", 0x1f),
            ("?", 0x7f),
        ] {
            assert_eq!(typed(key, None, CTRL), Some(vec![byte]), "Ctrl+{key}");
            assert_eq!(typed(key, None, CTRL | ALT), Some(vec![0x1b, byte]));
        }
        assert_eq!(typed("1", None, CTRL), None);
        // AltGr arrives as Ctrl+Alt with the character it types.
        let alt_gr = CTRL | ALT;
        assert_eq!(sent("q", Some("@"), alt_gr).as_deref(), Some("@"));
        assert_eq!(typed("c", Some("\x03"), alt_gr), Some(vec![0x1b, 0x03]));
    }

    #[test]
    fn mouse_events_need_a_program_that_asks_for_them() {
        let old = TermMode::MOUSE_REPORT_CLICK;
        let sgr = old | TermMode::SGR_MOUSE;
        assert_eq!(encode_mouse_event(TermMode::NONE, 0, 1, 1, true), None);
        assert_eq!(encode_mouse_event(TermMode::SGR_MOUSE, 0, 1, 1, true), None);
        let event = |mode, col, row, down| encode_mouse_event(mode, 0, col, row, down);
        assert_eq!(event(sgr, 0, 0, true).unwrap(), b"\x1b[<0;1;1M");
        assert_eq!(event(sgr, 299, 9, false).unwrap(), b"\x1b[<0;300;10m");
        assert_eq!(event(old, 0, 1, true).unwrap(), b"\x1b[M\x20\x21\x22");
        assert_eq!(event(old, 222, 222, true).unwrap()[4..], [255, 255]);
        // The old form has one byte for a position, and none for which button was released.
        assert_eq!(event(old, 223, 0, true), None);
        assert_eq!(event(old, 0, 223, true), None);
        assert_eq!(event(old, 0, 0, false), None);
    }

    #[test]
    fn the_wheel_sends_a_bounded_number_of_arrow_keys() {
        assert_eq!(encode_alt_scroll(2, TermMode::NONE), b"\x1b[A\x1b[A");
        assert_eq!(encode_alt_scroll(-1, TermMode::NONE), b"\x1b[B");
        assert_eq!(encode_alt_scroll(1, TermMode::APP_CURSOR), b"\x1bOA");
        assert_eq!(encode_alt_scroll(-1, TermMode::APP_CURSOR), b"\x1bOB");
        assert_eq!(encode_alt_scroll(0, TermMode::NONE), b"");
        assert_eq!(encode_alt_scroll(i32::MIN, TermMode::NONE).len(), 30);
    }

    #[test]
    fn ctrl_c_encodes_etx() {
        assert_eq!(ctrl_char_to_byte('c'), Some(0x03));
        assert_eq!(ctrl_char_to_byte('C'), Some(0x03));
        assert_eq!(ctrl_char_to_byte('l'), Some(0x0c));
    }
}
