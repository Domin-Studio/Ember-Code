//! Git integration through the `git` command line. Using the CLI (rather than
//! a library) means the user's hooks, credential helpers, signing and config
//! all apply exactly as in their terminal.
//!
//! Every command runs with `GIT_TERMINAL_PROMPT=0`, so a missing credential
//! fails with an error instead of waiting for input nobody can type, and on
//! Windows without flashing a console window.

mod blame;
mod conflict;
mod diff;
mod status;

pub use blame::{BlameLine, date_of, parse_porcelain};
pub use conflict::{Conflict, Resolution, find_conflicts, may_have_conflicts};
pub use diff::{DiffRow, Hunk, HunkKind, RowKind, diff_rows, line_diff, side_by_side};
pub use status::{Change, Entry, Status, parse_status};

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

#[derive(Debug)]
pub enum GitError {
    NotInstalled,
    Failed { command: String, message: String },
    Io(std::io::Error),
}

impl std::fmt::Display for GitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GitError::NotInstalled => write!(f, "Git isn't installed or isn't on PATH"),
            GitError::Failed { command, message } => write!(f, "git {command} failed: {message}"),
            GitError::Io(e) => write!(f, "couldn't run git: {e}"),
        }
    }
}

impl std::error::Error for GitError {}

pub type Result<T, E = GitError> = std::result::Result<T, E>;

fn git_command(cwd: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(cwd).env("GIT_TERMINAL_PROMPT", "0").env("GIT_OPTIONAL_LOCKS", "0").args([
        "-c",
        "core.quotepath=off",
        "-c",
        "color.ui=false",
    ]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn run<I, S>(cwd: &Path, args: I) -> Result<Output>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let args: Vec<_> = args.into_iter().map(|a| a.as_ref().to_os_string()).collect();
    let output = git_command(cwd).args(&args).output().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => GitError::NotInstalled,
        _ => GitError::Io(e),
    })?;
    if output.status.success() {
        Ok(output)
    } else {
        let command = args.iter().take(1).map(|a| a.to_string_lossy()).collect::<Vec<_>>().join(" ");
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let message = stderr
            .lines()
            .chain(stdout.lines())
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with("hint:"))
            .unwrap_or("unknown error")
            .to_string();
        Err(GitError::Failed { command, message })
    }
}

/// Like [`run`], with `input` written to the command's stdin.
fn run_with_input(cwd: &Path, args: &[String], input: &[u8]) -> Result<Output> {
    use std::io::Write as _;
    use std::process::Stdio;
    let mut child = git_command(cwd)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => GitError::NotInstalled,
            _ => GitError::Io(e),
        })?;
    // Write from another thread so a full stdout pipe can't deadlock us.
    let mut stdin = child.stdin.take().expect("piped stdin");
    let input = input.to_vec();
    let writer = std::thread::spawn(move || stdin.write_all(&input));
    let output = child.wait_with_output().map_err(GitError::Io)?;
    let _ = writer.join();
    if output.status.success() {
        Ok(output)
    } else {
        let message = String::from_utf8_lossy(&output.stderr).lines().next().unwrap_or("unknown error").to_string();
        Err(GitError::Failed { command: args.first().cloned().unwrap_or_default(), message })
    }
}

/// A branch in the repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    pub name: String,
    pub is_current: bool,
    pub is_remote: bool,
}

/// A Git working tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repo {
    /// Top-level directory of the working tree.
    pub root: PathBuf,
}

impl Repo {
    /// The repository containing `path`, if any.
    pub fn discover(path: &Path) -> Option<Repo> {
        let dir = if path.is_dir() { path } else { path.parent()? };
        let out = run(dir, ["rev-parse", "--show-toplevel"]).ok()?;
        let top = String::from_utf8(out.stdout).ok()?;
        let root = PathBuf::from(top.trim());
        // Git prints forward slashes on Windows; canonicalize for comparisons.
        let root = strip_verbatim(root.canonicalize().unwrap_or(root));
        Some(Repo { root })
    }

    fn rel<'a>(&self, path: &'a Path) -> &'a Path {
        path.strip_prefix(&self.root).unwrap_or(path)
    }

    pub fn status(&self) -> Result<Status> {
        let out = run(&self.root, ["status", "--porcelain=v2", "--branch", "-z", "--untracked-files=all"])?;
        Ok(parse_status(&out.stdout, &self.root))
    }

    /// The committed (HEAD) contents of `path` with `\n` line endings, or
    /// `None` if it isn't in HEAD.
    pub fn head_text(&self, path: &Path) -> Option<String> {
        let rel = self.rel(path).to_string_lossy().replace('\\', "/");
        let out = run(&self.root, ["show".to_string(), format!("HEAD:{rel}")]).ok()?;
        // Compared with editor text, which always uses `\n`.
        String::from_utf8(out.stdout).ok().map(|t| t.replace("\r\n", "\n"))
    }

    fn with_paths(&self, base: &[&str], paths: &[PathBuf]) -> Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let mut args: Vec<String> = base.iter().map(|s| s.to_string()).collect();
        args.push("--".into());
        args.extend(paths.iter().map(|p| self.rel(p).to_string_lossy().into_owned()));
        run(&self.root, args).map(|_| ())
    }

    /// Who last changed 0-based `line` of `path`. With `contents` (the
    /// unsaved text), lines changed since the last commit are reported as
    /// uncommitted. `Ok(None)` if git printed nothing usable.
    pub fn blame_line(&self, path: &Path, line: usize, contents: Option<&str>) -> Result<Option<BlameLine>> {
        let rel = self.rel(path).to_string_lossy().replace('\\', "/");
        let mut args = vec!["blame".to_string(), "--porcelain".into(), "-L".into(), format!("{0},{0}", line + 1)];
        if contents.is_some() {
            args.extend(["--contents".into(), "-".into()]);
        }
        args.extend(["--".into(), rel]);
        let out = match contents {
            Some(text) => run_with_input(&self.root, &args, text.as_bytes())?,
            None => run(&self.root, &args)?,
        };
        Ok(parse_porcelain(&String::from_utf8_lossy(&out.stdout)))
    }

    /// Stashes all changes, untracked files included. Returns git's message.
    pub fn stash(&self) -> Result<String> {
        let out = run(&self.root, ["stash", "push", "--include-untracked"])?;
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    /// Applies and drops the latest stash.
    pub fn stash_pop(&self) -> Result<()> {
        run(&self.root, ["stash", "pop"]).map(|_| ())
    }

    pub fn stage(&self, paths: &[PathBuf]) -> Result<()> {
        self.with_paths(&["add", "-A"], paths)
    }

    pub fn stage_all(&self) -> Result<()> {
        run(&self.root, ["add", "-A"]).map(|_| ())
    }

    pub fn unstage(&self, paths: &[PathBuf]) -> Result<()> {
        // `reset HEAD` fails before the first commit; `rm --cached` covers that case.
        self.with_paths(&["reset", "-q", "HEAD"], paths)
            .or_else(|_| self.with_paths(&["rm", "--cached", "-q", "-r"], paths))
    }

    /// Throws away unstaged changes to tracked files (back to the index).
    /// Untracked files are not touched here; the UI moves them to the trash.
    pub fn discard(&self, paths: &[PathBuf]) -> Result<()> {
        self.with_paths(&["checkout", "-q"], paths)
    }

    /// Commits the staged changes; returns the new commit's short id and subject.
    pub fn commit(&self, message: &str) -> Result<String> {
        if message.trim().is_empty() {
            return Err(GitError::Failed { command: "commit".into(), message: "the commit message is empty".into() });
        }
        run(&self.root, ["commit", "-q", "-m", message])?;
        let out = run(&self.root, ["log", "-1", "--format=%h %s"])?;
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    pub fn branches(&self) -> Result<Vec<Branch>> {
        let out = run(&self.root, ["branch", "-a", "--format=%(HEAD)%00%(refname:short)%00%(refname)"])?;
        let text = String::from_utf8_lossy(&out.stdout);
        Ok(text
            .lines()
            .filter_map(|line| {
                let mut parts = line.split('\0');
                let head = parts.next()?;
                let name = parts.next()?.to_string();
                let full = parts.next()?;
                if full.ends_with("/HEAD") || name.is_empty() {
                    return None;
                }
                Some(Branch { name, is_current: head == "*", is_remote: full.starts_with("refs/remotes/") })
            })
            .collect())
    }

    /// Switches branches. A remote branch (`origin/feature`) checks out a local tracking branch.
    pub fn checkout(&self, branch: &Branch) -> Result<()> {
        if branch.is_remote {
            let local = branch.name.split_once('/').map(|(_, b)| b).unwrap_or(&branch.name);
            run(&self.root, ["switch", "-q", "--track", "-c", local, &branch.name])
                .or_else(|_| run(&self.root, ["switch", "-q", local]))
                .map(|_| ())
        } else {
            run(&self.root, ["switch", "-q", &branch.name]).map(|_| ())
        }
    }

    pub fn fetch(&self) -> Result<()> {
        run(&self.root, ["fetch", "--prune", "-q"]).map(|_| ())
    }

    /// Fast-forward only: never creates merge commits behind the user's back.
    pub fn pull(&self) -> Result<()> {
        run(&self.root, ["pull", "--ff-only", "-q"]).map(|_| ())
    }

    pub fn push(&self) -> Result<()> {
        run(&self.root, ["push", "-q"]).map(|_| ())
    }
}

/// Strips the `\\?\` prefix `canonicalize` adds on Windows.
fn strip_verbatim(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC") => PathBuf::from(rest),
        _ => p,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh repository with a local identity (never touches the user's config).
    fn repo() -> (tempfile::TempDir, Repo) {
        let dir = tempfile::tempdir().unwrap();
        let root = strip_verbatim(dir.path().canonicalize().unwrap());
        run(&root, ["init", "-q", "-b", "main"]).unwrap();
        run(&root, ["config", "user.name", "Ember Test"]).unwrap();
        run(&root, ["config", "user.email", "test@example.invalid"]).unwrap();
        run(&root, ["config", "commit.gpgsign", "false"]).unwrap();
        // Independent of the machine's global autocrlf setting.
        run(&root, ["config", "core.autocrlf", "false"]).unwrap();
        (dir, Repo { root })
    }

    #[test]
    fn discover_status_stage_commit_and_branches() {
        let (_d, repo) = repo();
        assert_eq!(Repo::discover(&repo.root).unwrap().root, repo.root);
        let file = repo.root.join("a.txt");
        std::fs::write(&file, "one\n").unwrap();

        let s = repo.status().unwrap();
        assert_eq!(s.branch.as_deref(), Some("main"));
        assert_eq!(s.entries.len(), 1);
        assert_eq!(s.entries[0].worktree, Change::Untracked);

        repo.stage(std::slice::from_ref(&file)).unwrap();
        assert_eq!(repo.status().unwrap().entries[0].index, Change::Added);
        repo.unstage(std::slice::from_ref(&file)).unwrap();
        assert_eq!(repo.status().unwrap().entries[0].worktree, Change::Untracked, "unstage before first commit");

        repo.stage_all().unwrap();
        let summary = repo.commit("First commit").unwrap();
        assert!(summary.ends_with("First commit"), "{summary}");
        assert!(repo.status().unwrap().entries.is_empty());
        assert_eq!(repo.head_text(&file).as_deref(), Some("one\n"));

        std::fs::write(&file, "two\n").unwrap();
        let s = repo.status().unwrap();
        assert_eq!((s.entries[0].index, s.entries[0].worktree), (Change::Unmodified, Change::Modified));
        repo.discard(std::slice::from_ref(&file)).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "one\n");

        run(&repo.root, ["branch", "feature"]).unwrap();
        let branches = repo.branches().unwrap();
        assert!(branches.iter().any(|b| b.name == "main" && b.is_current));
        let feature = branches.iter().find(|b| b.name == "feature").unwrap().clone();
        repo.checkout(&feature).unwrap();
        assert_eq!(repo.status().unwrap().branch.as_deref(), Some("feature"));
    }

    #[test]
    fn errors_are_readable() {
        let (_d, repo) = repo();
        let err = repo.commit("   ").unwrap_err().to_string();
        assert!(err.contains("empty"), "{err}");
        let err = repo.commit("nothing staged").unwrap_err().to_string();
        assert!(err.starts_with("git commit failed: "), "{err}");
        assert!(!err.ends_with(": "), "has a reason: {err}");
    }

    #[test]
    fn not_a_repository() {
        let dir = tempfile::tempdir().unwrap();
        // A temp dir may sit inside some repository on a developer machine;
        // only assert when git itself says it isn't in one.
        if run(dir.path(), ["rev-parse", "--git-dir"]).is_err() {
            assert!(Repo::discover(dir.path()).is_none());
        }
    }

    #[test]
    fn stash_and_blame() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let git = |args: &[&str]| {
            let ok = std::process::Command::new("git").current_dir(root).args(args).status().unwrap().success();
            assert!(ok, "git {args:?}");
        };
        git(&["init", "-q"]);
        git(&["config", "user.name", "Test Author"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["config", "core.autocrlf", "false"]);
        std::fs::write(root.join("a.txt"), "one\ntwo\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "First lines"]);
        let repo = Repo::discover(root).unwrap();
        let file = repo.root.join("a.txt");

        let b = repo.blame_line(&file, 1, None).unwrap().unwrap();
        assert_eq!((b.author.as_str(), b.summary.as_str(), b.uncommitted), ("Test Author", "First lines", false));
        let b = repo.blame_line(&file, 1, Some("one\nchanged\n")).unwrap().unwrap();
        assert!(b.uncommitted, "unsaved edits count as uncommitted");

        std::fs::write(&file, "one\ntwo\nthree\n").unwrap();
        std::fs::write(repo.root.join("new.txt"), "n").unwrap();
        repo.stash().unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "one\ntwo\n");
        assert!(!repo.root.join("new.txt").exists(), "untracked files are stashed too");
        repo.stash_pop().unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "one\ntwo\nthree\n");
        assert!(repo.root.join("new.txt").exists());
    }
}
