//! Workspace folders, the explorer's file tree, quick-open file lists and
//! file operations. Directory contents are read lazily, one level at a time.

pub mod watch;

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use std::cmp::Ordering;
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum ProjectError {
    #[error("{0} already exists")]
    AlreadyExists(PathBuf),
    #[error("invalid name `{0}`")]
    InvalidName(String),
    #[error("{path}: {source}")]
    Io { path: PathBuf, source: std::io::Error },
    #[error("couldn't move {path} to the recycle bin: {message}")]
    Trash { path: PathBuf, message: String },
    #[error("can't move {0} into itself")]
    IntoItself(PathBuf),
}

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> ProjectError + '_ {
    move |source| ProjectError::Io { path: path.to_path_buf(), source }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    /// Matched by .gitignore: shown, but dimmed.
    pub is_ignored: bool,
}

/// One workspace folder with its ignore rules.
pub struct Root {
    pub path: PathBuf,
    gitignore: Gitignore,
    exclude: Gitignore,
}

impl Root {
    /// `exclude` patterns use gitignore syntax (e.g. `**/.git`) and hide entries entirely.
    pub fn new(path: impl Into<PathBuf>, exclude: &[String]) -> Self {
        let path = path.into();
        let mut gi = GitignoreBuilder::new(&path);
        gi.add(path.join(".gitignore"));
        gi.add(path.join(".git").join("info").join("exclude"));
        let gitignore = gi.build().unwrap_or_else(|_| Gitignore::empty());
        let mut ex = GitignoreBuilder::new(&path);
        for pattern in exclude {
            let _ = ex.add_line(None, pattern);
        }
        let exclude = ex.build().unwrap_or_else(|_| Gitignore::empty());
        Self { path, gitignore, exclude }
    }

    pub fn name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.display().to_string())
    }

    fn is_excluded(&self, path: &Path, is_dir: bool) -> bool {
        path.strip_prefix(&self.path).is_ok() && self.exclude.matched_path_or_any_parents(path, is_dir).is_ignore()
    }

    fn is_gitignored(&self, path: &Path, is_dir: bool) -> bool {
        path.strip_prefix(&self.path).is_ok() && self.gitignore.matched_path_or_any_parents(path, is_dir).is_ignore()
    }

    /// Lists one directory: folders first, then files, natural case-insensitive order.
    pub fn read_dir(&self, dir: &Path) -> Result<Vec<Entry>, ProjectError> {
        let mut entries = Vec::new();
        for item in std::fs::read_dir(dir).map_err(io(dir))? {
            let Ok(item) = item else { continue };
            let path = item.path();
            let is_dir = item.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if self.is_excluded(&path, is_dir) {
                continue;
            }
            entries.push(Entry {
                name: item.file_name().to_string_lossy().into_owned(),
                is_ignored: self.is_gitignored(&path, is_dir),
                path,
                is_dir,
            });
        }
        entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| natural_cmp(&a.name, &b.name)));
        Ok(entries)
    }

    /// All files for quick open, respecting .gitignore and exclusions, up to `limit`.
    pub fn files(&self, limit: usize) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let walker = ignore::WalkBuilder::new(&self.path).hidden(false).git_global(false).require_git(false).build();
        for entry in walker.flatten() {
            if out.len() >= limit {
                break;
            }
            let is_file = entry.file_type().is_some_and(|t| t.is_file());
            if is_file && !self.is_excluded(entry.path(), false) {
                out.push(entry.into_path());
            }
        }
        out
    }
}

/// Case-insensitive comparison that orders digit runs numerically (`file2` < `file10`).
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut ai, mut bi) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (ai.peek().copied(), bi.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars<'_>>| {
                    let mut s = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        s.push(c);
                        it.next();
                    }
                    s
                };
                let (na, nb) = (take(&mut ai), take(&mut bi));
                let (ta, tb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
                let ord = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(x), Some(y)) => {
                let ord = x.to_lowercase().cmp(y.to_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
                ai.next();
                bi.next();
            }
        }
    }
}

fn validate_name(name: &str) -> Result<(), ProjectError> {
    let bad = name.is_empty()
        || name == "."
        || name == ".."
        || name.contains(['/', '\\'])
        || (cfg!(windows) && name.contains(['<', '>', ':', '"', '|', '?', '*']))
        || name.ends_with(' ')
        || (cfg!(windows) && name.ends_with('.'));
    if bad { Err(ProjectError::InvalidName(name.to_string())) } else { Ok(()) }
}

/// Creates an empty file `name` in `dir`. Fails if it exists.
pub fn create_file(dir: &Path, name: &str) -> Result<PathBuf, ProjectError> {
    validate_name(name)?;
    let path = dir.join(name);
    std::fs::OpenOptions::new().write(true).create_new(true).open(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            ProjectError::AlreadyExists(path.clone())
        } else {
            io(&path)(e)
        }
    })?;
    Ok(path)
}

/// Creates directory `name` in `dir`. Fails if it exists.
pub fn create_dir(dir: &Path, name: &str) -> Result<PathBuf, ProjectError> {
    validate_name(name)?;
    let path = dir.join(name);
    if path.exists() {
        return Err(ProjectError::AlreadyExists(path));
    }
    std::fs::create_dir(&path).map_err(io(&path))?;
    Ok(path)
}

/// Renames `from` to `new_name` in the same directory. Never overwrites.
pub fn rename(from: &Path, new_name: &str) -> Result<PathBuf, ProjectError> {
    validate_name(new_name)?;
    let to = from.with_file_name(new_name);
    // Allow case-only renames on case-insensitive filesystems.
    let same_file = to.exists() && from.to_string_lossy().eq_ignore_ascii_case(&to.to_string_lossy());
    if to.exists() && !same_file {
        return Err(ProjectError::AlreadyExists(to));
    }
    std::fs::rename(from, &to).map_err(io(from))?;
    Ok(to)
}

/// Moves `from` (a file or folder) into the folder `dir`, keeping its name.
/// Never overwrites; moving a folder into itself or a sub-folder fails;
/// moving into the folder it's already in does nothing.
pub fn move_into(from: &Path, dir: &Path) -> Result<PathBuf, ProjectError> {
    let name = from.file_name().ok_or_else(|| ProjectError::InvalidName(from.display().to_string()))?;
    if dir.starts_with(from) {
        return Err(ProjectError::IntoItself(from.to_path_buf()));
    }
    if from.parent() == Some(dir) {
        return Ok(from.to_path_buf());
    }
    let to = dir.join(name);
    if to.exists() {
        return Err(ProjectError::AlreadyExists(to));
    }
    std::fs::rename(from, &to).map_err(io(from))?;
    Ok(to)
}

/// Moves a file or folder to the OS recycle bin (never a permanent delete).
pub fn move_to_trash(path: &Path) -> Result<(), ProjectError> {
    trash::delete(path).map_err(|e| ProjectError::Trash { path: path.to_path_buf(), message: e.to_string() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn names(entries: &[Entry]) -> Vec<&str> {
        entries.iter().map(|e| e.name.as_str()).collect()
    }

    #[test]
    fn natural_sort() {
        let mut v = vec!["file10", "File2", "file1", "a", "B"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, vec!["a", "B", "file1", "File2", "file10"]);
    }

    #[test]
    fn read_dir_sorts_hides_excluded_and_marks_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join(".git")).unwrap();
        fs::create_dir(root.join("src")).unwrap();
        fs::create_dir(root.join("target")).unwrap();
        fs::write(root.join(".gitignore"), "target/\n*.log\n").unwrap();
        fs::write(root.join("b.rs"), "").unwrap();
        fs::write(root.join("a.log"), "").unwrap();

        let r = Root::new(root, &["**/.git".to_string()]);
        let entries = r.read_dir(root).unwrap();
        assert_eq!(names(&entries), vec!["src", "target", ".gitignore", "a.log", "b.rs"]);
        let ignored: Vec<&str> = entries.iter().filter(|e| e.is_ignored).map(|e| e.name.as_str()).collect();
        assert_eq!(ignored, vec!["target", "a.log"]);
    }

    #[test]
    fn files_respects_gitignore_and_exclude() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("src/deep")).unwrap();
        fs::create_dir(root.join("out")).unwrap();
        fs::write(root.join(".gitignore"), "out/\n").unwrap();
        fs::write(root.join("src/deep/x.rs"), "").unwrap();
        fs::write(root.join("out/gen.rs"), "").unwrap();
        fs::write(root.join("secret.tmp"), "").unwrap();
        let r = Root::new(root, &["*.tmp".to_string()]);
        let mut files: Vec<String> =
            r.files(100).iter().map(|p| p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/")).collect();
        files.sort();
        assert_eq!(files, vec![".gitignore", "src/deep/x.rs"]);
    }

    #[test]
    fn create_rename_never_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let a = create_file(dir.path(), "a.txt").unwrap();
        assert!(matches!(create_file(dir.path(), "a.txt"), Err(ProjectError::AlreadyExists(_))));
        create_file(dir.path(), "b.txt").unwrap();
        assert!(matches!(rename(&a, "b.txt"), Err(ProjectError::AlreadyExists(_))));
        let c = rename(&a, "c.txt").unwrap();
        assert!(c.exists() && !a.exists());
        assert!(matches!(create_dir(dir.path(), "x/y"), Err(ProjectError::InvalidName(_))));
        assert!(matches!(create_file(dir.path(), ".."), Err(ProjectError::InvalidName(_))));
    }

    #[test]
    fn move_into_folders() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("src/deep")).unwrap();
        fs::create_dir(root.join("docs")).unwrap();
        fs::write(root.join("a.txt"), "a").unwrap();
        fs::write(root.join("docs/a.txt"), "other").unwrap();

        let moved = move_into(&root.join("a.txt"), &root.join("src")).unwrap();
        assert_eq!(moved, root.join("src/a.txt"));
        assert_eq!(fs::read_to_string(&moved).unwrap(), "a");
        assert!(!root.join("a.txt").exists());

        assert!(
            matches!(move_into(&moved, &root.join("docs")), Err(ProjectError::AlreadyExists(_))),
            "never overwrites"
        );
        assert!(matches!(move_into(&root.join("src"), &root.join("src/deep")), Err(ProjectError::IntoItself(_))));
        assert!(matches!(move_into(&root.join("src"), &root.join("src")), Err(ProjectError::IntoItself(_))));
        assert_eq!(move_into(&moved, &root.join("src")).unwrap(), moved, "same folder: nothing to do");

        let folder = move_into(&root.join("src"), &root.join("docs")).unwrap();
        assert!(folder.join("deep").is_dir() && folder.join("a.txt").is_file(), "folders move with their contents");
    }
}
