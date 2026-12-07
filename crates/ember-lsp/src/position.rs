//! Converting between char offsets and LSP positions (line + column in the
//! negotiated encoding: UTF-8 bytes or UTF-16 code units).

use lsp_types::Position;
use ropey::Rope;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf16,
    /// Columns counted in characters (plugins use these; never negotiated with servers).
    Utf32,
}

impl Encoding {
    fn units(self, c: char) -> u32 {
        match self {
            Encoding::Utf8 => c.len_utf8() as u32,
            Encoding::Utf16 => c.len_utf16() as u32,
            Encoding::Utf32 => 1,
        }
    }
}

pub fn char_to_position(rope: &Rope, offset: usize, enc: Encoding) -> Position {
    let offset = offset.min(rope.len_chars());
    let line = rope.char_to_line(offset);
    let start = rope.line_to_char(line);
    let character = rope.slice(start..offset).chars().map(|c| enc.units(c)).sum();
    Position { line: line as u32, character }
}

/// Positions past the end of a line clamp to the line end (as the spec requires).
pub fn position_to_char(rope: &Rope, pos: Position, enc: Encoding) -> usize {
    let line = (pos.line as usize).min(rope.len_lines().saturating_sub(1));
    let start = rope.line_to_char(line);
    let mut units = 0;
    let mut offset = start;
    for c in rope.line(line).chars() {
        if c == '\n' || c == '\r' || units >= pos.character {
            break;
        }
        units += enc.units(c);
        offset += 1;
    }
    offset
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_counts_surrogate_pairs() {
        let rope = Rope::from_str("a🔥b\nżx");
        // '🔥' is 2 UTF-16 units and 4 UTF-8 bytes; 'ż' is 1 unit / 2 bytes.
        assert_eq!(char_to_position(&rope, 2, Encoding::Utf16), Position { line: 0, character: 3 });
        assert_eq!(char_to_position(&rope, 2, Encoding::Utf8), Position { line: 0, character: 5 });
        assert_eq!(char_to_position(&rope, 5, Encoding::Utf16), Position { line: 1, character: 1 });
        assert_eq!(position_to_char(&rope, Position { line: 0, character: 3 }, Encoding::Utf16), 2);
        assert_eq!(position_to_char(&rope, Position { line: 1, character: 2 }, Encoding::Utf8), 5);
    }

    #[test]
    fn clamps_out_of_range() {
        let rope = Rope::from_str("ab\ncd");
        assert_eq!(position_to_char(&rope, Position { line: 0, character: 99 }, Encoding::Utf16), 2);
        assert_eq!(position_to_char(&rope, Position { line: 9, character: 1 }, Encoding::Utf16), 4);
        assert_eq!(char_to_position(&rope, 99, Encoding::Utf8), Position { line: 1, character: 2 });
    }
}
