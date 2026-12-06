//! Recursive file watching with batching, for the explorer and open editors.

use notify::{EventKind, RecursiveMode, Watcher as _};
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

/// Events closer together than this are delivered as one batch.
pub const BATCH_WINDOW: Duration = Duration::from_millis(150);

/// What changed in one batch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// Directories whose listing may have changed (entries created, removed, renamed).
    pub dirs: Vec<PathBuf>,
    /// Paths whose contents may have changed.
    pub files: Vec<PathBuf>,
    /// Git's own state changed (HEAD, index or refs): commits, staging or
    /// branch switches done outside Ember Code.
    pub git: bool,
}

/// Keeps watching until dropped.
pub struct Watcher {
    _inner: notify::RecommendedWatcher,
}

/// Watches `root` recursively and calls `on_change` from a background thread.
/// Changes inside `.git` are ignored (Git touches it constantly).
pub fn watch(root: &Path, on_change: impl Fn(Changes) + Send + 'static) -> notify::Result<Watcher> {
    let (tx, rx) = mpsc::channel::<notify::Result<notify::Event>>();
    let mut inner = notify::recommended_watcher(tx)?;
    inner.watch(root, RecursiveMode::Recursive)?;
    std::thread::Builder::new()
        .name("ember-file-watcher".into())
        .spawn(move || {
            // Ends when the watcher (and with it the sender) is dropped.
            while let Ok(first) = rx.recv() {
                let mut batch = vec![first];
                while let Ok(next) = rx.recv_timeout(BATCH_WINDOW) {
                    batch.push(next);
                }
                let changes = summarize(batch.into_iter().filter_map(Result::ok));
                if !changes.dirs.is_empty() || !changes.files.is_empty() || changes.git {
                    on_change(changes);
                }
            }
        })
        .map_err(|e| notify::Error::generic(&e.to_string()))?;
    Ok(Watcher { _inner: inner })
}

fn in_git_dir(path: &Path) -> bool {
    path.components().any(|c| matches!(c, Component::Normal(n) if n == ".git"))
}

/// The parts of `.git` that matter for status: HEAD, the index and refs.
fn is_git_state(path: &Path) -> bool {
    let mut after_git = path.components().skip_while(|c| !matches!(c, Component::Normal(n) if *n == ".git")).skip(1);
    match after_git.next() {
        Some(Component::Normal(n)) => {
            n == "HEAD" || n == "index" || n == "refs" || n == "MERGE_HEAD" || n == "packed-refs"
        }
        _ => false,
    }
}

/// Turns raw events into deduplicated, sorted directory and file lists.
pub fn summarize(events: impl IntoIterator<Item = notify::Event>) -> Changes {
    let mut dirs = BTreeSet::new();
    let mut files = BTreeSet::new();
    let mut git = false;
    for event in events {
        let structural = matches!(event.kind, EventKind::Create(_) | EventKind::Remove(_) | EventKind::Any)
            || matches!(event.kind, EventKind::Modify(notify::event::ModifyKind::Name(_)));
        let content = matches!(event.kind, EventKind::Modify(_) | EventKind::Create(_) | EventKind::Any);
        for path in event.paths {
            if in_git_dir(&path) {
                git |= is_git_state(&path);
                continue;
            }
            if structural && let Some(parent) = path.parent() {
                dirs.insert(parent.to_path_buf());
            }
            if content {
                files.insert(path);
            }
        }
    }
    Changes { dirs: dirs.into_iter().collect(), files: files.into_iter().collect(), git }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{CreateKind, DataChange, ModifyKind, RemoveKind};
    use std::sync::{Arc, Mutex};

    fn ev(kind: EventKind, path: &str) -> notify::Event {
        notify::Event::new(kind).add_path(PathBuf::from(path))
    }

    #[test]
    fn summarize_dedupes_and_skips_git() {
        let changes = summarize([
            ev(EventKind::Create(CreateKind::File), "/p/src/a.rs"),
            ev(EventKind::Modify(ModifyKind::Data(DataChange::Content)), "/p/src/a.rs"),
            ev(EventKind::Modify(ModifyKind::Data(DataChange::Content)), "/p/README.md"),
            ev(EventKind::Remove(RemoveKind::File), "/p/src/b.rs"),
            ev(EventKind::Create(CreateKind::File), "/p/.git/index.lock"),
        ]);
        assert_eq!(changes.dirs, [PathBuf::from("/p/src")]);
        assert_eq!(changes.files, [PathBuf::from("/p/README.md"), PathBuf::from("/p/src/a.rs")]);
        assert!(!changes.git, "index.lock alone isn't a state change");
        let commit =
            summarize([ev(EventKind::Modify(ModifyKind::Data(DataChange::Content)), "/p/.git/refs/heads/main")]);
        assert!(commit.git && commit.dirs.is_empty() && commit.files.is_empty());
    }

    #[test]
    fn real_watcher_reports_a_new_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let seen = Arc::new(Mutex::new(Vec::<Changes>::new()));
        let sink = seen.clone();
        let _w = watch(&root, move |c| sink.lock().unwrap().push(c)).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        std::fs::write(root.join("new.txt"), "hi").unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let found = seen.lock().unwrap().iter().any(|c| c.files.iter().any(|f| f.ends_with("new.txt")));
            if found {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "no event within 10 s: {:?}", seen.lock().unwrap());
            std::thread::sleep(Duration::from_millis(50));
        }
        let all = seen.lock().unwrap();
        assert!(all.iter().any(|c| c.dirs.iter().any(|d| d.ends_with(root.file_name().unwrap()))));
    }
}
