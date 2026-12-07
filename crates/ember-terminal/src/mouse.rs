//! Mouse reports for programs that ask for the mouse (vim, htop, less,
//! tmux…): xterm's encodings, without and with UTF-8 or SGR coordinates.

/// A mouse button, or a wheel step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
}

/// What happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseAction {
    Press,
    Release,
    /// The pointer moved to another cell (with `button` held, if any).
    Move,
}

/// Modifier keys held with a mouse event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MouseModifiers {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

/// How the program asked for reports.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MouseEncoding {
    /// `CSI < b ; x ; y M/m` (any coordinates, which button was released).
    pub sgr: bool,
    /// Coordinates as UTF-8 characters (up to 2015) in the classic format.
    pub utf8: bool,
}

/// The bytes reporting `action` of `button` at a 0-based screen cell, or
/// `None` if this encoding can't express it (a cell too far right or down
/// for the classic format).
pub fn mouse_report(
    button: Option<MouseButton>,
    action: MouseAction,
    row: usize,
    col: usize,
    mods: MouseModifiers,
    encoding: MouseEncoding,
) -> Option<Vec<u8>> {
    let base = match button {
        Some(MouseButton::Left) => 0,
        Some(MouseButton::Middle) => 1,
        Some(MouseButton::Right) => 2,
        Some(MouseButton::WheelUp) => 64,
        Some(MouseButton::WheelDown) => 65,
        // Motion with no button held.
        None => 3,
    };
    let wheel = matches!(button, Some(MouseButton::WheelUp | MouseButton::WheelDown));
    if wheel && action != MouseAction::Press {
        return None;
    }
    let mut code = base;
    if action == MouseAction::Move {
        code += 32;
    }
    if mods.shift {
        code += 4;
    }
    if mods.alt {
        code += 8;
    }
    if mods.ctrl {
        code += 16;
    }
    let (x, y) = (col + 1, row + 1);
    if encoding.sgr {
        let end = if action == MouseAction::Release { 'm' } else { 'M' };
        return Some(format!("\x1b[<{code};{x};{y}{end}").into_bytes());
    }
    // The classic format can't say which button was released.
    if action == MouseAction::Release {
        code = 3 + (code & !3 & !64);
    }
    let mut out = b"\x1b[M".to_vec();
    out.push(32 + code as u8);
    for v in [x, y] {
        let n = 32 + v;
        if encoding.utf8 {
            if n > 2047 {
                return None;
            }
            let mut buf = [0; 4];
            out.extend_from_slice(char::from_u32(n as u32)?.encode_utf8(&mut buf).as_bytes());
        } else {
            if n > 255 {
                return None;
            }
            out.push(n as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: MouseModifiers = MouseModifiers { shift: false, alt: false, ctrl: false };
    const CLASSIC: MouseEncoding = MouseEncoding { sgr: false, utf8: false };
    const SGR: MouseEncoding = MouseEncoding { sgr: true, utf8: false };

    #[test]
    fn classic_presses_releases_and_motion() {
        let left = Some(MouseButton::Left);
        // Button 0 at column 1, row 1: ESC [ M space ! !
        assert_eq!(mouse_report(left, MouseAction::Press, 0, 0, NONE, CLASSIC).unwrap(), b"\x1b[M !!");
        assert_eq!(mouse_report(left, MouseAction::Release, 0, 0, NONE, CLASSIC).unwrap(), b"\x1b[M#!!");
        let right = Some(MouseButton::Right);
        assert_eq!(mouse_report(right, MouseAction::Press, 4, 9, NONE, CLASSIC).unwrap(), b"\x1b[M\"*%");
        // Dragging with the left button, then moving with none.
        assert_eq!(mouse_report(left, MouseAction::Move, 0, 1, NONE, CLASSIC).unwrap(), b"\x1b[M@\"!");
        assert_eq!(mouse_report(None, MouseAction::Move, 0, 1, NONE, CLASSIC).unwrap(), b"\x1b[MC\"!");
    }

    #[test]
    fn modifiers_and_wheel() {
        let ctrl_shift = MouseModifiers { shift: true, alt: false, ctrl: true };
        let r = mouse_report(Some(MouseButton::Left), MouseAction::Press, 0, 0, ctrl_shift, SGR).unwrap();
        assert_eq!(r, b"\x1b[<20;1;1M");
        let alt = MouseModifiers { alt: true, ..NONE };
        let r = mouse_report(Some(MouseButton::Middle), MouseAction::Press, 0, 0, alt, SGR).unwrap();
        assert_eq!(r, b"\x1b[<9;1;1M");
        assert_eq!(
            mouse_report(Some(MouseButton::WheelUp), MouseAction::Press, 2, 3, NONE, SGR).unwrap(),
            b"\x1b[<64;4;3M"
        );
        assert_eq!(
            mouse_report(Some(MouseButton::WheelDown), MouseAction::Press, 0, 0, NONE, CLASSIC).unwrap(),
            b"\x1b[Ma!!"
        );
        assert_eq!(mouse_report(Some(MouseButton::WheelUp), MouseAction::Release, 0, 0, NONE, SGR), None);
    }

    #[test]
    fn sgr_names_the_released_button_and_any_size() {
        let r = mouse_report(Some(MouseButton::Right), MouseAction::Release, 299, 499, NONE, SGR).unwrap();
        assert_eq!(r, b"\x1b[<2;500;300m");
        let r = mouse_report(Some(MouseButton::Left), MouseAction::Move, 0, 0, NONE, SGR).unwrap();
        assert_eq!(r, b"\x1b[<32;1;1M");
    }

    #[test]
    fn classic_limits_and_utf8_coordinates() {
        let left = Some(MouseButton::Left);
        assert!(mouse_report(left, MouseAction::Press, 0, 222, NONE, CLASSIC).is_some());
        assert_eq!(mouse_report(left, MouseAction::Press, 0, 223, NONE, CLASSIC), None, "beyond column 223");
        let utf8 = MouseEncoding { sgr: false, utf8: true };
        let r = mouse_report(left, MouseAction::Press, 0, 299, NONE, utf8).unwrap();
        // Column 300 + 32 = 332 = U+014C, two bytes in UTF-8.
        assert_eq!(r, "\x1b[M \u{14c}!".as_bytes());
        assert_eq!(mouse_report(left, MouseAction::Press, 0, 2015, NONE, utf8), None);
    }
}
