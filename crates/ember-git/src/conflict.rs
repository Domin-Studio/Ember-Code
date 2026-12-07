//! Merge conflict markers in a file's text, as Git writes them:
//!
//! ```text
//! <<<<<<< HEAD
//! our lines            (current change)
//! ||||||| base         (only with merge.conflictStyle = diff3 / zdiff3)
//! the common ancestor
//! =======
//! their lines          (incoming change)
//! >>>>>>> feature
//! ```

use std::ops::Range;

/// One conflict, by 0-based line numbers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    /// The `<<<<<<<` line.
    pub start: usize,
    /// The `|||||||` line, when the common ancestor is shown.
    pub base: Option<usize>,
    /// The `=======` line.
    pub separator: usize,
    /// The `>>>>>>>` line.
    pub end: usize,
}

/// Which side of a conflict to keep.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolution {
    Current,
    Incoming,
    Both,
}

impl Conflict {
    /// Lines of the current change (ours).
    pub fn current(&self) -> Range<usize> {
        self.start + 1..self.base.unwrap_or(self.separator)
    }

    /// Lines of the incoming change (theirs).
    pub fn incoming(&self) -> Range<usize> {
        self.separator + 1..self.end
    }

    /// The lines kept by `resolution`, in order.
    pub fn kept(&self, resolution: Resolution) -> Vec<Range<usize>> {
        match resolution {
            Resolution::Current => vec![self.current()],
            Resolution::Incoming => vec![self.incoming()],
            Resolution::Both => vec![self.current(), self.incoming()],
        }
    }

    /// Whether `line` is inside the conflict, markers included.
    pub fn contains(&self, line: usize) -> bool {
        (self.start..=self.end).contains(&line)
    }
}

/// `line` is the marker `m` (seven characters), alone or followed by a space.
fn is_marker(line: &str, m: &str) -> bool {
    line.strip_prefix(m).is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '\t', '\r', '\n']))
}

/// The conflicts in `lines` (each line, or at least its first 8 characters).
/// Incomplete blocks are ignored.
pub fn find_conflicts<S: AsRef<str>>(lines: impl IntoIterator<Item = S>) -> Vec<Conflict> {
    let mut found = Vec::new();
    let (mut start, mut base, mut separator) = (None, None, None);
    for (i, line) in lines.into_iter().enumerate() {
        let line = line.as_ref();
        if is_marker(line, "<<<<<<<") {
            // A new start abandons an unfinished block.
            (start, base, separator) = (Some(i), None, None);
        } else if start.is_some() && separator.is_none() && base.is_none() && is_marker(line, "|||||||") {
            base = Some(i);
        } else if start.is_some() && separator.is_none() && is_marker(line, "=======") {
            separator = Some(i);
        } else if let (Some(s), Some(sep)) = (start, separator)
            && is_marker(line, ">>>>>>>")
        {
            found.push(Conflict { start: s, base, separator: sep, end: i });
            (start, base, separator) = (None, None, None);
        }
    }
    found
}

/// Whether `text` might hold a conflict (a quick check before [`find_conflicts`]).
/// `chunks` are consecutive pieces of the text; a marker may span two.
pub fn may_have_conflicts<'a>(chunks: impl IntoIterator<Item = &'a str>) -> bool {
    const MARK: &str = "<<<<<<<";
    let mut tail = String::new();
    for chunk in chunks {
        tail.push_str(&chunk[..chunk.len().min(MARK.len())]);
        if tail.contains(MARK) || chunk.contains(MARK) {
            return true;
        }
        // Keep the end of this chunk (on a char boundary) to join with the next.
        let mut from = chunk.len().saturating_sub(MARK.len() - 1);
        while !chunk.is_char_boundary(from) {
            from += 1;
        }
        tail = chunk[from..].to_string();
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<&str> {
        text.lines().collect()
    }

    #[test]
    fn finds_two_way_and_diff3_conflicts() {
        let text = "a\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> feature\nb\n<<<<<<< HEAD\nx\n||||||| base\nold\n=======\ny\n>>>>>>> other\n";
        let found = find_conflicts(lines(text));
        assert_eq!(
            found,
            vec![
                Conflict { start: 1, base: None, separator: 3, end: 5 },
                Conflict { start: 7, base: Some(9), separator: 11, end: 13 },
            ]
        );
        assert_eq!(found[0].current(), 2..3);
        assert_eq!(found[0].incoming(), 4..5);
        assert_eq!(found[1].current(), 8..9, "the base isn't part of ours");
        assert_eq!(found[1].kept(Resolution::Both), vec![8..9, 12..13]);
        assert!(found[0].contains(1) && found[0].contains(5) && !found[0].contains(6));
    }

    #[test]
    fn ignores_lookalikes_and_incomplete_blocks() {
        // Longer runs, markers inside lines, and a block without its end.
        let text = "<<<<<<<< not a marker\n=======x\n  <<<<<<< indented\n<<<<<<< HEAD\nours\n=======\n";
        assert!(find_conflicts(lines(text)).is_empty());
        // Empty sides are fine; a bare marker line counts.
        let found = find_conflicts(lines("<<<<<<<\n=======\n>>>>>>>\n"));
        assert_eq!(found, vec![Conflict { start: 0, base: None, separator: 1, end: 2 }]);
        assert!(found[0].current().is_empty() && found[0].incoming().is_empty());
    }

    #[test]
    fn quick_check_sees_markers_across_chunks() {
        assert!(may_have_conflicts(["abc\n<<<", "<<<< HEAD\n"]));
        assert!(may_have_conflicts(["x", "<<<<<<<"]));
        assert!(!may_have_conflicts(["<<<<<<", "\n<"]));
        assert!(!may_have_conflicts(["no markers here", "é<<<"]));
    }
}
