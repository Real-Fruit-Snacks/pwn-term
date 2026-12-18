//! Keyboard & paste encoder converting `winit` key events into VT100/xterm escape sequences.

use alacritty_terminal::term::TermMode;
use winit::event::KeyEvent;
use winit::keyboard::{Key, ModifiersState, NamedKey};

/// Encode a `winit::event::KeyEvent` into bytes to send to the PTY.
pub fn encode_key(event: &KeyEvent, mods: ModifiersState, mode: TermMode) -> Option<Vec<u8>> {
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
            if ctrl {
                let first = s.chars().next()?;
                let byte = ctrl_char_to_byte(first)?;
                if alt {
                    Some(vec![0x1b, byte])
                } else {
                    Some(vec![byte])
                }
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
pub fn encode_paste(text: &str, mode: TermMode) -> Vec<u8> {
    let normalized = text.replace("\r\n", "\r").replace('\n', "\r");
    if mode.contains(TermMode::BRACKETED_PASTE) {
        let mut out = Vec::with_capacity(normalized.len() + 12);
        out.extend_from_slice(b"\x1b[200~");
        // Strip nested paste-end escape sequences for safety.
        let safe = normalized.replace("\x1b[201~", "");
        out.extend_from_slice(safe.as_bytes());
        out.extend_from_slice(b"\x1b[201~");
        out
    } else {
        normalized.into_bytes()
    }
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
    }

    #[test]
    fn ctrl_c_encodes_etx() {
        assert_eq!(ctrl_char_to_byte('c'), Some(0x03));
        assert_eq!(ctrl_char_to_byte('C'), Some(0x03));
        assert_eq!(ctrl_char_to_byte('l'), Some(0x0c));
    }
}
