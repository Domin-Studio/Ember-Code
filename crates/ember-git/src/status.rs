//! Parsing `git status --porcelain=v2 --branch -z`.

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Change {
    Unmodified,
    Modified,
    Added,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
    Untracked,
    Conflicted,
}

impl Change {
    fn from_code(c: u8) -> Change {
        match c {
            b'M' => Change::Modified,
            b'A' => Change::Added,
            b'D' => Change::Deleted,
            b'R' => Change::Renamed,
            b'C' => Change::Copied,
            b'T' => Change::TypeChanged,
            b'U' => Change::Conflicted,
            _ => Change::Unmodified,
        }
    }

    /// One-letter badge, as in other editors.
    pub fn letter(self) -> &'static str {
        match self {
            Change::Unmodified => "",
            Change::Modified | Change::TypeChanged => "M",
            Change::Added => "A",
            Change::Deleted => "D",
            Change::Renamed => "R",
            Change::Copied => "C",
            Change::Untracked => "U",
            Change::Conflicted => "!",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Absolute path (the new path for renames).
    pub path: PathBuf,
    pub orig_path: Option<PathBuf>,
    /// Staged change.
    pub index: Change,
    /// Unstaged change (`Untracked` for new files, `Conflicted` for merge conflicts).
    pub worktree: Change,
}

impl Entry {
    pub fn is_staged(&self) -> bool {
        self.index != Change::Unmodified && self.worktree != Change::Conflicted
    }
    pub fn has_unstaged(&self) -> bool {
        self.worktree != Change::Unmodified
    }
    /// The change to show for this file in the explorer.
    pub fn display_change(&self) -> Change {
        if self.worktree != Change::Unmodified { self.worktree } else { self.index }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// Current branch, or `None` when HEAD is detached.
    pub branch: Option<String>,
    /// Commit id of HEAD (`None` before the first commit).
    pub head: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub entries: Vec<Entry>,
}

/// Parses NUL-separated porcelain v2 output; paths are made absolute under `root`.
pub fn parse_status(raw: &[u8], root: &Path) -> Status {
    let mut status = Status::default();
    let text = String::from_utf8_lossy(raw);
    let mut fields = text.split('\0').peekable();
    let abs = |p: &str| root.join(p);
    while let Some(record) = fields.next() {
        if record.is_empty() {
            continue;
        }
        if let Some(header) = record.strip_prefix("# ") {
            let (key, value) = header.split_once(' ').unwrap_or((header, ""));
            match key {
                "branch.head" if value != "(detached)" => status.branch = Some(value.to_string()),
                "branch.oid" if value != "(initial)" => status.head = Some(value.to_string()),
                "branch.upstream" => status.upstream = Some(value.to_string()),
                "branch.ab" => {
                    for part in value.split(' ') {
                        if let Some(n) = part.strip_prefix('+') {
                            status.ahead = n.parse().unwrap_or(0);
                        } else if let Some(n) = part.strip_prefix('-') {
                            status.behind = n.parse().unwrap_or(0);
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        let kind = record.as_bytes()[0];
        match kind {
            b'1' | b'2' | b'u' => {
                // `1 XY sub mH mI mW hH hI path`, `2 … Xscore path` + origPath field, `u XY sub m1 m2 m3 mW h1 h2 h3 path`.
                let fixed = match kind {
                    b'1' => 8,
                    b'2' => 9,
                    _ => 10,
                };
                let mut parts = record.splitn(fixed + 1, ' ');
                let _ = parts.next();
                let xy = parts.next().unwrap_or("..").as_bytes().to_vec();
                let path = parts.nth(fixed - 2).unwrap_or_default();
                let orig = if kind == b'2' { fields.next().map(abs) } else { None };
                let (index, worktree) = if kind == b'u' {
                    (Change::Unmodified, Change::Conflicted)
                } else {
                    (Change::from_code(xy[0]), Change::from_code(*xy.get(1).unwrap_or(&b'.')))
                };
                status.entries.push(Entry { path: abs(path), orig_path: orig, index, worktree });
            }
            b'?' => status.entries.push(Entry {
                path: abs(&record[2..]),
                orig_path: None,
                index: Change::Unmodified,
                worktree: Change::Untracked,
            }),
            _ => {}
        }
    }
    status
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_branch_and_all_entry_kinds() {
        let raw = [
            "# branch.oid 1234",
            "# branch.head main",
            "# branch.upstream origin/main",
            "# branch.ab +2 -1",
            "1 .M N... 100644 100644 100644 aaa bbb src/lib.rs",
            "1 A. N... 000000 100644 100644 000 ccc new file.txt",
            "2 R. N... 100644 100644 100644 ddd eee R100 renamed.rs",
            "old.rs",
            "u UU N... 100644 100644 100644 100644 f1 f2 f3 conflict.rs",
            "? notes/todo.md",
            "",
        ]
        .join("\0");
        let s = parse_status(raw.as_bytes(), Path::new("/repo"));
        assert_eq!(s.branch.as_deref(), Some("main"));
        assert_eq!(s.head.as_deref(), Some("1234"));
        assert_eq!(s.upstream.as_deref(), Some("origin/main"));
        assert_eq!((s.ahead, s.behind), (2, 1));
        assert_eq!(s.entries.len(), 5);
        assert_eq!(s.entries[0].path, Path::new("/repo/src/lib.rs"));
        assert_eq!((s.entries[0].index, s.entries[0].worktree), (Change::Unmodified, Change::Modified));
        assert_eq!(s.entries[1].path, Path::new("/repo/new file.txt"), "spaces in paths");
        assert_eq!(s.entries[1].index, Change::Added);
        assert_eq!(s.entries[2].index, Change::Renamed);
        assert_eq!(s.entries[2].orig_path.as_deref(), Some(Path::new("/repo/old.rs")));
        assert_eq!(s.entries[3].worktree, Change::Conflicted);
        assert_eq!(s.entries[4].worktree, Change::Untracked);
        assert_eq!(s.entries[4].display_change().letter(), "U");
    }

    #[test]
    fn detached_head() {
        let s = parse_status(b"# branch.oid abc\0# branch.head (detached)\0", Path::new("/r"));
        assert_eq!(s.branch, None);
    }
}
