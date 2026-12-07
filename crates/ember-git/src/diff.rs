//! Line-level diff of the editor's text against the committed version, for
//! the gutter markers.

use similar::{ChangeTag, DiffOp, TextDiffConfig};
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Same,
    Added,
    Removed,
    /// An empty row on one side of a side-by-side diff, facing lines that
    /// exist only on the other side.
    Filler,
}

/// One line of an inline diff, with its 1-based number on each side.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffRow {
    pub kind: RowKind,
    pub text: String,
    pub old: Option<usize>,
    pub new: Option<usize>,
}

/// Both texts merged into one list of lines: unchanged, removed (from
/// `base`) and added (in `current`), removed lines before their replacement.
pub fn diff_rows(base: &str, current: &str) -> Vec<DiffRow> {
    let mut config = TextDiffConfig::default();
    config.timeout(Duration::from_millis(200));
    let diff = config.diff_lines(base, current);
    diff.iter_all_changes()
        .map(|c| DiffRow {
            kind: match c.tag() {
                ChangeTag::Equal => RowKind::Same,
                ChangeTag::Delete => RowKind::Removed,
                ChangeTag::Insert => RowKind::Added,
            },
            text: c.value().trim_end_matches(['\n', '\r']).to_string(),
            old: c.old_index().map(|i| i + 1),
            new: c.new_index().map(|i| i + 1),
        })
        .collect()
}

/// The two sides of a side-by-side diff, row for row: `base` on the left
/// (unchanged and removed lines) and `current` on the right (unchanged and
/// added lines). A block of removed lines faces the added lines that replace
/// it; the shorter side is padded with [`RowKind::Filler`] rows, so both
/// sides have the same number of rows and scroll together.
pub fn side_by_side(base: &str, current: &str) -> (Vec<DiffRow>, Vec<DiffRow>) {
    let filler = || DiffRow { kind: RowKind::Filler, text: String::new(), old: None, new: None };
    let (mut left, mut right) = (Vec::new(), Vec::new());
    let rows = diff_rows(base, current);
    let mut i = 0;
    while i < rows.len() {
        if rows[i].kind == RowKind::Same {
            left.push(rows[i].clone());
            right.push(rows[i].clone());
            i += 1;
            continue;
        }
        // A change block: removed lines, then added lines.
        let start = i;
        while i < rows.len() && rows[i].kind == RowKind::Removed {
            i += 1;
        }
        let removed = &rows[start..i];
        let mid = i;
        while i < rows.len() && rows[i].kind == RowKind::Added {
            i += 1;
        }
        let added = &rows[mid..i];
        for k in 0..removed.len().max(added.len()) {
            left.push(removed.get(k).cloned().unwrap_or_else(filler));
            right.push(added.get(k).cloned().unwrap_or_else(filler));
        }
    }
    (left, right)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_rows() {
        let rows = diff_rows("a\nb\nc\n", "a\nB\nc\nd\n");
        let view: Vec<(RowKind, &str, Option<usize>, Option<usize>)> =
            rows.iter().map(|r| (r.kind, r.text.as_str(), r.old, r.new)).collect();
        assert_eq!(
            view,
            vec![
                (RowKind::Same, "a", Some(1), Some(1)),
                (RowKind::Removed, "b", Some(2), None),
                (RowKind::Added, "B", None, Some(2)),
                (RowKind::Same, "c", Some(3), Some(3)),
                (RowKind::Added, "d", None, Some(4)),
            ]
        );
        assert!(diff_rows("", "").is_empty());
        assert!(diff_rows("x\n", "").iter().all(|r| r.kind == RowKind::Removed), "a deleted file");
    }

    #[test]
    fn side_by_side_aligns_changes() {
        let (left, right) = side_by_side("a\nb\nc\nd\n", "a\nB1\nB2\nc\n");
        let view = |rows: &[DiffRow]| rows.iter().map(|r| (r.kind, r.text.clone())).collect::<Vec<_>>();
        use RowKind::*;
        let s = |k, t: &str| (k, t.to_string());
        assert_eq!(view(&left), vec![s(Same, "a"), s(Removed, "b"), s(Filler, ""), s(Same, "c"), s(Removed, "d")]);
        assert_eq!(view(&right), vec![s(Same, "a"), s(Added, "B1"), s(Added, "B2"), s(Same, "c"), s(Filler, "")]);
        // Line numbers stay those of each side.
        assert_eq!(left.iter().map(|r| r.old).collect::<Vec<_>>(), vec![Some(1), Some(2), None, Some(3), Some(4)]);
        assert_eq!(right.iter().map(|r| r.new).collect::<Vec<_>>(), vec![Some(1), Some(2), Some(3), Some(4), None]);
        // A new file: everything on the right.
        let (left, right) = side_by_side("", "x\ny\n");
        assert!(left.iter().all(|r| r.kind == Filler) && left.len() == 2);
        assert!(right.iter().all(|r| r.kind == Added));
    }

    #[test]
    fn added_modified_deleted() {
        let base = "a\nb\nc\nd\n";
        assert!(line_diff(base, base).is_empty());
        assert_eq!(line_diff(base, "a\nNEW\nb\nc\nd\n"), vec![Hunk { kind: HunkKind::Added, lines: 1..2 }]);
        assert_eq!(line_diff(base, "a\nB\nc\nd\n"), vec![Hunk { kind: HunkKind::Modified, lines: 1..2 }]);
        assert_eq!(line_diff(base, "a\nd\n"), vec![Hunk { kind: HunkKind::Deleted, lines: 1..1 }]);
    }
}
