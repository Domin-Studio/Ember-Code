//! Line-level diff of the editor's text against the committed version, for
//! the gutter markers.

use similar::{DiffOp, TextDiffConfig};
use std::ops::Range;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HunkKind {
    Added,
    Modified,
    /// Lines were removed just above `lines.start` (`lines` is empty).
    Deleted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub kind: HunkKind,
    /// 0-based line range in the current text.
    pub lines: Range<usize>,
}

/// Changed line ranges of `current` relative to `base`. Gives up and
/// approximates after 50 ms on pathological inputs.
pub fn line_diff(base: &str, current: &str) -> Vec<Hunk> {
    let mut config = TextDiffConfig::default();
    config.timeout(Duration::from_millis(50));
    let diff = config.diff_lines(base, current);
    diff.ops()
        .iter()
        .filter_map(|op| match *op {
            DiffOp::Equal { .. } => None,
            DiffOp::Insert { new_index, new_len, .. } => {
                Some(Hunk { kind: HunkKind::Added, lines: new_index..new_index + new_len })
            }
            DiffOp::Delete { new_index, .. } => Some(Hunk { kind: HunkKind::Deleted, lines: new_index..new_index }),
            DiffOp::Replace { new_index, new_len, .. } => {
                Some(Hunk { kind: HunkKind::Modified, lines: new_index..new_index + new_len })
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn added_modified_deleted() {
        let base = "a\nb\nc\nd\n";
        assert!(line_diff(base, base).is_empty());
        assert_eq!(line_diff(base, "a\nNEW\nb\nc\nd\n"), vec![Hunk { kind: HunkKind::Added, lines: 1..2 }]);
        assert_eq!(line_diff(base, "a\nB\nc\nd\n"), vec![Hunk { kind: HunkKind::Modified, lines: 1..2 }]);
        assert_eq!(line_diff(base, "a\nd\n"), vec![Hunk { kind: HunkKind::Deleted, lines: 1..1 }]);
    }
}
