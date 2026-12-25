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
/// `\u{009b}200~`) bracketed-paste markers to a fixed point and strips remaining ESC / C1 CSI
/// bytes so pasted text can never prematurely terminate bracketed paste or inject escapes.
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
        .filter(|&c| c != '\x1b' && c != '\u{009b}')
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
    fn ctrl_c_encodes_etx() {
        assert_eq!(ctrl_char_to_byte('c'), Some(0x03));
        assert_eq!(ctrl_char_to_byte('C'), Some(0x03));
        assert_eq!(ctrl_char_to_byte('l'), Some(0x0c));
    }
}
