//! Encoding of special keys as the byte sequences xterm-compatible programs expect.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Enter,
    Backspace,
    Tab,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    /// F1–F12.
    F(u8),
    /// A printable key pressed with Ctrl and/or Alt.
    Char(char),
}

impl Key {
    /// Maps a GPUI key name (`enter`, `up`, `f5`, `a`, …).
    pub fn from_name(name: &str) -> Option<Key> {
        Some(match name {
            "enter" => Key::Enter,
            "backspace" => Key::Backspace,
            "tab" => Key::Tab,
            "escape" => Key::Escape,
            "up" => Key::Up,
            "down" => Key::Down,
            "left" => Key::Left,
            "right" => Key::Right,
            "home" => Key::Home,
            "end" => Key::End,
            "pageup" => Key::PageUp,
            "pagedown" => Key::PageDown,
            "insert" => Key::Insert,
            "delete" => Key::Delete,
            "space" => Key::Char(' '),
            f if f.len() >= 2 && f.starts_with('f') && f[1..].chars().all(|c| c.is_ascii_digit()) => {
                let n: u8 = f[1..].parse().ok()?;
                if !(1..=12).contains(&n) {
                    return None;
                }
                Key::F(n)
            }
            s => {
                let mut chars = s.chars();
                let c = chars.next()?;
                if chars.next().is_some() {
                    return None;
                }
                Key::Char(c)
            }
        })
    }
}

fn esc(mut bytes: Vec<u8>, alt: bool) -> Vec<u8> {
    if alt {
        bytes.insert(0, 0x1b);
    }
    bytes
}

/// The control code for Ctrl+`c`, as terminals define it.
fn ctrl_code(c: char) -> Option<u8> {
    Some(match c.to_ascii_lowercase() {
        c @ 'a'..='z' => c as u8 & 0x1f,
        '@' | ' ' | '2' => 0x00,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' => 0x1e,
        '_' | '-' | '7' | '/' => 0x1f,
        '?' | '8' => 0x7f,
        _ => return None,
    })
}

/// Bytes for a key press, or `None` if the key should arrive as typed text
/// instead (plain printable characters go through the IME path).
pub fn key_bytes(key: Key, ctrl: bool, alt: bool, shift: bool, app_cursor: bool) -> Option<Vec<u8>> {
    // xterm modifier parameter: 1 + shift + 2·alt + 4·ctrl.
    let m = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(ctrl);
    let cursor = |c: char| -> Vec<u8> {
        if m > 1 {
            format!("\x1b[1;{m}{c}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{c}").into_bytes()
        } else {
            format!("\x1b[{c}").into_bytes()
        }
    };
    let tilde = |n: u8| -> Vec<u8> {
        if m > 1 { format!("\x1b[{n};{m}~").into_bytes() } else { format!("\x1b[{n}~").into_bytes() }
    };
    Some(match key {
        Key::Enter => esc(b"\r".to_vec(), alt),
        Key::Backspace => esc(vec![if ctrl { 0x08 } else { 0x7f }], alt),
        Key::Tab if shift => b"\x1b[Z".to_vec(),
        Key::Tab => esc(b"\t".to_vec(), alt),
        Key::Escape => esc(b"\x1b".to_vec(), alt),
        Key::Up => cursor('A'),
        Key::Down => cursor('B'),
        Key::Right => cursor('C'),
        Key::Left => cursor('D'),
        Key::Home => cursor('H'),
        Key::End => cursor('F'),
        Key::Insert => tilde(2),
        Key::Delete => tilde(3),
        Key::PageUp => tilde(5),
        Key::PageDown => tilde(6),
        Key::F(n @ 1..=4) => {
            let c = (b'P' + n - 1) as char;
            if m > 1 { format!("\x1b[1;{m}{c}").into_bytes() } else { format!("\x1bO{c}").into_bytes() }
        }
        Key::F(n) => tilde(match n {
            5 => 15,
            6 => 17,
            7 => 18,
            8 => 19,
            9 => 20,
            10 => 21,
            11 => 23,
            12 => 24,
            _ => return None,
        }),
        Key::Char(c) if ctrl => esc(vec![ctrl_code(c)?], alt),
        Key::Char(c) if alt => {
            let mut buf = [0u8; 4];
            esc(c.encode_utf8(&mut buf).as_bytes().to_vec(), true)
        }
        Key::Char(_) => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(name: &str, ctrl: bool, alt: bool, shift: bool) -> Option<Vec<u8>> {
        key_bytes(Key::from_name(name).unwrap(), ctrl, alt, shift, false)
    }

    #[test]
    fn basic_keys() {
        assert_eq!(k("enter", false, false, false).unwrap(), b"\r");
        assert_eq!(k("backspace", false, false, false).unwrap(), b"\x7f");
        assert_eq!(k("backspace", true, false, false).unwrap(), b"\x08");
        assert_eq!(k("tab", false, false, true).unwrap(), b"\x1b[Z");
        assert_eq!(k("escape", false, false, false).unwrap(), b"\x1b");
        assert_eq!(k("delete", false, false, false).unwrap(), b"\x1b[3~");
        assert_eq!(k("pageup", false, false, false).unwrap(), b"\x1b[5~");
    }

    #[test]
    fn cursor_keys_and_modifiers() {
        assert_eq!(k("up", false, false, false).unwrap(), b"\x1b[A");
        assert_eq!(key_bytes(Key::Up, false, false, false, true).unwrap(), b"\x1bOA", "application cursor mode");
        assert_eq!(k("left", true, false, false).unwrap(), b"\x1b[1;5D", "Ctrl+Left");
        assert_eq!(k("right", true, false, true).unwrap(), b"\x1b[1;6C", "Ctrl+Shift+Right");
        assert_eq!(k("delete", true, false, false).unwrap(), b"\x1b[3;5~");
    }

    #[test]
    fn function_keys() {
        assert_eq!(k("f1", false, false, false).unwrap(), b"\x1bOP");
        assert_eq!(k("f4", false, false, true).unwrap(), b"\x1b[1;2S");
        assert_eq!(k("f5", false, false, false).unwrap(), b"\x1b[15~");
        assert_eq!(k("f12", false, false, false).unwrap(), b"\x1b[24~");
        assert!(Key::from_name("f13").is_none());
    }

    #[test]
    fn control_and_alt_characters() {
        assert_eq!(k("c", true, false, false).unwrap(), [0x03], "Ctrl+C");
        assert_eq!(k("d", true, false, false).unwrap(), [0x04], "Ctrl+D");
        assert_eq!(k("w", true, false, false).unwrap(), [0x17], "Ctrl+W");
        assert_eq!(k("[", true, false, false).unwrap(), [0x1b]);
        assert_eq!(k("space", true, false, false).unwrap(), [0x00]);
        assert_eq!(k("b", false, true, false).unwrap(), b"\x1bb", "Alt+B");
        assert_eq!(k("x", false, false, false), None, "plain characters arrive as text");
    }
}
