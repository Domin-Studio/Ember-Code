//! Soft wrapping: where long lines break into visual rows.
//!
//! Widths are measured in display columns (tabs expanded to the next tab
//! stop, every other char one column), which matches a monospace font.
//! A line breaks after the last blank that fits, or mid-word when a single
//! word is wider than the row. Rows after the first are indented like the
//! line itself (as VS Code's default), unless that would take over half a row.

use crate::Buffer;
use ropey::RopeSlice;

/// Breaks for one line of the rope (which may end with its newline).
fn line_breaks(line: RopeSlice<'_>, cols: usize, tab: usize) -> Vec<usize> {
    // A line can only overflow if it could be wider than a row.
    let n = line.len_chars();
    if n * tab.max(1) <= cols || (n <= cols && !line.chars().any(|c| c == '\t')) {
        Vec::new()
    } else {
        wrap_line(line.chars(), cols, tab)
    }
}

/// Display width that rows after the first are indented by: the line's own
/// indentation, or nothing if that would leave less than half a row.
pub fn continuation_indent(chars: impl Iterator<Item = char>, cols: usize, tab: usize) -> usize {
    let tab = tab.max(1);
    let mut w = 0;
    for ch in chars {
        match ch {
            ' ' => w += 1,
            '\t' => w += tab - w % tab,
            _ => break,
        }
    }
    if w * 2 > cols { 0 } else { w }
}

/// Char columns where each visual row after the first starts, for one line.
pub fn wrap_line(chars: impl Iterator<Item = char> + Clone, cols: usize, tab: usize) -> Vec<usize> {
    let cols = cols.max(1);
    let tab = tab.max(1);
    let indent = continuation_indent(chars.clone(), cols, tab);
    let mut breaks = Vec::new();
    let mut row_start = 0usize; // char col where the current row starts
    let mut row_width = 0usize; // display width used on the current row
    let mut line_col = 0usize; // display col from the start of the line (for tab stops)
    let mut last_blank: Option<(usize, usize)> = None; // (char col after it, width up to it)
    for (i, ch) in chars.enumerate() {
        if ch == '\n' || ch == '\r' {
            break;
        }
        let w = if ch == '\t' { tab - line_col % tab } else { 1 };
        if row_width + w > cols && i > row_start && !ch.is_whitespace() {
            // Break after the last blank on this row, else right here.
            let at = match last_blank {
                Some((after, _)) if after > row_start => after,
                _ => i,
            };
            breaks.push(at);
            let carried = last_blank.filter(|&(after, _)| after == at).map_or(0, |(_, upto)| row_width - upto);
            row_width = indent + carried;
            row_start = at;
            last_blank = None;
        }
        row_width += w;
        line_col += w;
        if ch == ' ' || ch == '\t' {
            last_blank = Some((i + 1, row_width));
        }
    }
    breaks
}

/// Visual rows for a whole buffer at a given width.
#[derive(Clone, Debug, PartialEq)]
pub struct WrapMap {
    pub cols: usize,
    pub tab: usize,
    pub version: u64,
    /// First visual row of each line; one extra entry holds the row count.
    first_row: Vec<usize>,
    /// Row starts (char columns) after the first, per line.
    breaks: Vec<Vec<usize>>,
}

impl WrapMap {
    pub fn new(buffer: &Buffer, cols: usize, tab: usize) -> Self {
        let mut breaks: Vec<Vec<usize>> = buffer.rope().lines().map(|l| line_breaks(l, cols, tab)).collect();
        // ropey yields no line for an empty buffer's single empty line.
        if breaks.is_empty() {
            breaks.push(Vec::new());
        }
        let mut map = Self { cols, tab, version: buffer.version(), first_row: Vec::new(), breaks };
        map.recount();
        map
    }

    /// Re-wraps only the edited lines: `head` lines at the start and `tail`
    /// lines at the end are known to be unchanged since this map was made.
    pub fn update(&mut self, buffer: &Buffer, head: usize, tail: usize) {
        let old = self.breaks.len();
        let new = buffer.len_lines().max(1);
        let head = head.min(old).min(new);
        let tail = tail.min(old - head).min(new - head);
        let rope = buffer.rope();
        let fresh: Vec<Vec<usize>> =
            (head..new - tail).map(|l| line_breaks(rope.line(l), self.cols, self.tab)).collect();
        self.breaks.splice(head..old - tail, fresh);
        self.version = buffer.version();
        self.recount();
    }

    /// Recomputes the first row of every line from the breaks.
    fn recount(&mut self) {
        self.first_row.clear();
        self.first_row.reserve(self.breaks.len() + 1);
        let mut row = 0;
        for b in &self.breaks {
            self.first_row.push(row);
            row += 1 + b.len();
        }
        self.first_row.push(row);
    }

    pub fn rows(&self) -> usize {
        *self.first_row.last().unwrap_or(&1)
    }

    pub fn first_row(&self, line: usize) -> usize {
        self.first_row[line.min(self.first_row.len() - 1)]
    }

    pub fn breaks(&self, line: usize) -> &[usize] {
        self.breaks.get(line).map_or(&[], |b| b.as_slice())
    }

    /// Line and row-within-line of a visual row.
    pub fn row_to_line(&self, row: usize) -> (usize, usize) {
        let lines = self.breaks.len();
        let line = self.first_row[..lines].partition_point(|&r| r <= row).saturating_sub(1);
        (line, (row - self.first_row[line]).min(self.breaks[line].len()))
    }

    /// Row within its line for a char column: a column exactly at a break
    /// starts the next row.
    pub fn segment_of(&self, line: usize, col: usize) -> usize {
        self.breaks(line).partition_point(|&b| b <= col)
    }
}

#[cfg(test)]
mod tests {
    use super::{WrapMap, wrap_line};
    use crate::Buffer;

    fn wrap(s: &str, cols: usize) -> Vec<usize> {
        wrap_line(s.chars(), cols, 4)
    }

    #[test]
    fn breaks_after_blanks() {
        assert!(wrap("short", 10).is_empty());
        assert_eq!(wrap("hello world again", 8), vec![6, 12], "words stay whole");
        assert_eq!(wrap("hello world again", 11), vec![12], "a row can end exactly at the width");
        assert_eq!(wrap("abcdefghij", 4), vec![4, 8], "a long word breaks mid-word");
        assert_eq!(wrap("aa bbbbbbbbbb", 5), vec![3, 8], "then the long word is split");
        assert_eq!(wrap("exactly10!", 10), Vec::<usize>::new(), "fits exactly");
        assert_eq!(wrap("ab   cd", 4), vec![5], "trailing blanks stay on the row");
    }

    #[test]
    fn continuation_rows_keep_the_indent() {
        assert_eq!(wrap("    aaaa bbbb cccc", 12), vec![9, 14], "each row is 4 + 8 columns");
        assert_eq!(super::continuation_indent("        x".chars(), 12, 4), 0, "over half a row: no indent");
    }

    #[test]
    fn tabs_expand_to_stops() {
        // "\tx" is 5 columns wide with tab 4.
        assert_eq!(wrap_line("\tab cd".chars(), 6, 4), vec![4]);
    }

    #[test]
    fn map_rows_and_lookup() {
        let buffer = Buffer::from_text("one two three\nx\n\nfour five six seven");
        let map = WrapMap::new(&buffer, 8, 4);
        // "one two three" -> "one two " / "three"; "four five six seven" -> 3 rows.
        assert_eq!(map.breaks(0), &[8]);
        assert_eq!(map.rows(), 2 + 1 + 1 + 3);
        assert_eq!(map.first_row(3), 4);
        assert_eq!(map.row_to_line(0), (0, 0));
        assert_eq!(map.row_to_line(1), (0, 1));
        assert_eq!(map.row_to_line(2), (1, 0));
        assert_eq!(map.row_to_line(3), (2, 0));
        assert_eq!(map.row_to_line(6), (3, 2));
        assert_eq!(map.segment_of(0, 7), 0);
        assert_eq!(map.segment_of(0, 8), 1, "a column at a break starts the next row");
    }

    #[test]
    fn incremental_update_matches_a_full_rebuild() {
        use crate::{Edit, Transaction};
        let text = "short\na long line that wraps around\nmiddle\nanother long line here too\nend";
        let mut buffer = Buffer::from_text(text);
        let mut map = WrapMap::new(&buffer, 10, 4);
        buffer.take_line_changes();
        // Insert in the middle, including a new line; then delete across lines.
        let edits = [
            Edit::insert(text.find("middle").unwrap(), "inserted words go here\nand "),
            Edit { range: 2..9, text: String::new() },
            Edit::insert(0, "x"),
        ];
        for e in edits {
            buffer.apply(&Transaction::new(vec![e]).unwrap());
            let (head, tail) = buffer.take_line_changes().unwrap();
            map.update(&buffer, head, tail);
            assert_eq!(map, WrapMap::new(&buffer, 10, 4), "after {:?}", buffer.text());
        }
    }

    #[test]
    fn line_changes_accumulate() {
        use crate::{Edit, Transaction};
        let mut buffer = Buffer::from_text("a\nb\nc\nd\ne");
        assert_eq!(buffer.take_line_changes(), None);
        buffer.apply(&Transaction::new(vec![Edit::insert(2, "B")]).unwrap()); // line 1
        buffer.apply(&Transaction::new(vec![Edit::insert(7, "D")]).unwrap()); // line 3 (shifted by one)
        assert_eq!(buffer.take_line_changes(), Some((1, 1)), "lines 1..=3 touched, a and e not");
        assert_eq!(buffer.take_line_changes(), None);
    }

    #[test]
    fn empty_buffer_has_one_row() {
        let map = WrapMap::new(&Buffer::from_text(""), 8, 4);
        assert_eq!(map.rows(), 1);
        assert_eq!(map.row_to_line(0), (0, 0));
    }
}

#[cfg(test)]
mod perf_probe {
    #[test]
    #[ignore]
    fn rebuild_time_on_a_4mb_file() {
        let line = "    let value = some_function(argument_one, argument_two) + other_value * 42; // comment here\n";
        let text = line.repeat((4 << 20) / line.len());
        let buffer = crate::Buffer::from_text(&text);
        let t = std::time::Instant::now();
        let map = super::WrapMap::new(&buffer, 80, 4);
        eprintln!("PROBE full: {} lines -> {} rows in {:?}", buffer.len_lines(), map.rows(), t.elapsed());
        let mut buffer = buffer;
        let mut map = map;
        buffer.take_line_changes();
        let t = std::time::Instant::now();
        buffer.apply(&crate::Transaction::new(vec![crate::Edit::insert(text.len() / 2, "x")]).unwrap());
        let (h, tl) = buffer.take_line_changes().unwrap();
        map.update(&buffer, h, tl);
        eprintln!("PROBE one keystroke: {:?}", t.elapsed());
    }
}
