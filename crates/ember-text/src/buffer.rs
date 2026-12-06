//! Rope-backed text buffer. Text is stored with `\n` line endings; the original
//! line-ending style is remembered and restored on save.

use crate::transaction::Transaction;
use ropey::{Rope, RopeSlice};
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LineEnding {
    #[default]
    Lf,
    CrLf,
}

impl LineEnding {
    pub fn as_str(self) -> &'static str {
        match self {
            LineEnding::Lf => "\n",
            LineEnding::CrLf => "\r\n",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            LineEnding::Lf => "LF",
            LineEnding::CrLf => "CRLF",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Buffer {
    rope: Rope,
    line_ending: LineEnding,
    version: u64,
}

impl Buffer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Loads text, detecting the line ending from the first line break.
    pub fn from_text(text: &str) -> Self {
        let line_ending = match text.find('\n') {
            Some(i) if i > 0 && text.as_bytes()[i - 1] == b'\r' => LineEnding::CrLf,
            _ => LineEnding::Lf,
        };
        let rope = if text.contains('\r') {
            Rope::from_str(&text.replace("\r\n", "\n").replace('\r', "\n"))
        } else {
            Rope::from_str(text)
        };
        Self { rope, line_ending, version: 0 }
    }

    pub fn rope(&self) -> &Rope {
        &self.rope
    }
    pub fn version(&self) -> u64 {
        self.version
    }
    pub fn line_ending(&self) -> LineEnding {
        self.line_ending
    }
    pub fn set_line_ending(&mut self, le: LineEnding) {
        if self.line_ending != le {
            self.line_ending = le;
            self.version += 1;
        }
    }

    /// Text with `\n` endings (in-memory form).
    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    /// Text with the buffer's line ending, as it should be written to disk.
    pub fn to_disk_string(&self) -> String {
        match self.line_ending {
            LineEnding::Lf => self.rope.to_string(),
            LineEnding::CrLf => self.rope.to_string().replace('\n', "\r\n"),
        }
    }

    pub fn len_chars(&self) -> usize {
        self.rope.len_chars()
    }
    pub fn len_lines(&self) -> usize {
        self.rope.len_lines()
    }
    pub fn is_empty(&self) -> bool {
        self.rope.len_chars() == 0
    }

    pub fn char_at(&self, pos: usize) -> Option<char> {
        (pos < self.rope.len_chars()).then(|| self.rope.char(pos))
    }

    pub fn slice(&self, range: Range<usize>) -> RopeSlice<'_> {
        self.rope.slice(range)
    }

    /// Line contents without its trailing newline.
    pub fn line(&self, line: usize) -> RopeSlice<'_> {
        let start = self.rope.line_to_char(line);
        let end = start + self.line_len(line);
        self.rope.slice(start..end)
    }

    /// Length of a line in chars, excluding the newline.
    pub fn line_len(&self, line: usize) -> usize {
        let slice = self.rope.line(line);
        let len = slice.len_chars();
        if len > 0 && slice.char(len - 1) == '\n' { len - 1 } else { len }
    }

    pub fn line_to_char(&self, line: usize) -> usize {
        self.rope.line_to_char(line)
    }
    pub fn char_to_line(&self, pos: usize) -> usize {
        self.rope.char_to_line(pos)
    }

    /// (line, column) of a char offset; column counted in chars.
    pub fn line_col(&self, pos: usize) -> (usize, usize) {
        let line = self.rope.char_to_line(pos);
        (line, pos - self.rope.line_to_char(line))
    }

    /// Char offset of (line, column), clamping both to valid values.
    pub fn pos_at(&self, line: usize, col: usize) -> usize {
        let line = line.min(self.len_lines().saturating_sub(1));
        self.rope.line_to_char(line) + col.min(self.line_len(line))
    }

    /// Applies a transaction, bumps the version and returns the inverse.
    pub fn apply(&mut self, tx: &Transaction) -> Transaction {
        let inverse = tx.apply(&mut self.rope);
        if !tx.is_empty() {
            self.version += 1;
        }
        inverse
    }

    /// Leading whitespace of a line.
    pub fn indentation(&self, line: usize) -> String {
        self.line(line).chars().take_while(|c| *c == ' ' || *c == '\t').collect()
    }

    /// All non-overlapping matches of `needle` (plain text).
    pub fn find_all(&self, needle: &str, case_sensitive: bool) -> Vec<Range<usize>> {
        if needle.is_empty() {
            return Vec::new();
        }
        let hay = self.rope.to_string();
        let (hay, needle) = if case_sensitive {
            (hay, needle.to_string())
        } else {
            (hay.to_lowercase(), needle.to_lowercase())
        };
        // Lowercasing can change byte lengths, so convert byte offsets through the
        // searched string itself and only trust results when char counts match.
        if hay.chars().count() != self.rope.len_chars() {
            return Vec::new();
        }
        let needle_chars = needle.chars().count();
        let mut out = Vec::new();
        let mut byte_from = 0;
        let mut char_cursor = 0;
        let mut byte_cursor = 0;
        while let Some(found) = hay[byte_from..].find(&needle) {
            let byte_start = byte_from + found;
            char_cursor += hay[byte_cursor..byte_start].chars().count();
            byte_cursor = byte_start;
            out.push(char_cursor..char_cursor + needle_chars);
            byte_from = byte_start + needle.len();
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transaction::{Edit, Transaction};

    #[test]
    fn crlf_detected_normalized_and_restored() {
        let b = Buffer::from_text("a\r\nb\r\n");
        assert_eq!(b.line_ending(), LineEnding::CrLf);
        assert_eq!(b.text(), "a\nb\n");
        assert_eq!(b.to_disk_string(), "a\r\nb\r\n");
    }

    #[test]
    fn line_helpers() {
        let b = Buffer::from_text("  fn x\nyz");
        assert_eq!(b.len_lines(), 2);
        assert_eq!(b.line_len(0), 6);
        assert_eq!(b.line(1).to_string(), "yz");
        assert_eq!(b.indentation(0), "  ");
        assert_eq!(b.line_col(8), (1, 1));
        assert_eq!(b.pos_at(0, 100), 6);
        assert_eq!(b.pos_at(9, 0), 7);
    }

    #[test]
    fn apply_bumps_version() {
        let mut b = Buffer::from_text("abc");
        b.apply(&Transaction::new(vec![Edit::insert(3, "d")]).unwrap());
        assert_eq!(b.version(), 1);
        assert_eq!(b.text(), "abcd");
    }

    #[test]
    fn find_all_counts_chars_not_bytes() {
        let b = Buffer::from_text("héllo Hello hello");
        assert_eq!(b.find_all("hello", true), vec![12..17]);
        assert_eq!(b.find_all("HELLO", false), vec![6..11, 12..17]);
        assert_eq!(b.find_all("é", true), vec![1..2]);
    }
}
