//! Applying a staged update and rolling back if it doesn't start.
//!
//! Applying moves the running executable aside (both Windows and Unix allow
//! renaming a running program), puts the new one in its place, and records a
//! *pending* entry. Each launch of the new version counts an attempt; the app
//! calls [`Installer::mark_healthy`] once it has been running for a while (or
//! quits cleanly), which deletes the backup. If the new version is launched
//! more than [`MAX_ATTEMPTS`] times without ever becoming healthy, the next
//! launch restores the backup and restarts into it.

use crate::{Result, UpdateError};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const MAX_ATTEMPTS: u32 = 2;

#[derive(Debug, Default, Serialize, Deserialize)]
struct State {
    pending: Option<Pending>,
    /// Something the user should be told about on the next launch.
    notice: Option<Notice>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Pending {
    version: Version,
    from_version: Version,
    backup: PathBuf,
    attempts: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Notice {
    /// The update to `failed` didn't start; `restored` is running again.
    RolledBack { failed: Version, restored: Version },
}

/// What `main` should do after [`Installer::startup`].
#[derive(Debug, PartialEq, Eq)]
pub enum Startup {
    /// Nothing special.
    Normal,
    /// First launch after updating from `from`.
    JustUpdated { from: Version },
    /// Show this notice in the UI.
    Notice(Notice),
    /// The update was rolled back; start `exe` (the restored version) and exit.
    Relaunch { exe: PathBuf },
}

pub struct Installer {
    state_path: PathBuf,
    exe: PathBuf,
}

impl Installer {
    /// `data_dir`: where update state lives; `exe`: the installed executable.
    pub fn new(data_dir: &Path, exe: PathBuf) -> Self {
        Self { state_path: data_dir.join("update-state.json"), exe }
    }

    pub fn exe(&self) -> &Path {
        &self.exe
    }

    fn backup_path(&self) -> PathBuf {
        sibling(&self.exe, ".old")
    }

    fn load(&self) -> State {
        fs::read(&self.state_path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    fn save(&self, state: &State) -> Result<()> {
        if let Some(dir) = self.state_path.parent() {
            fs::create_dir_all(dir).map_err(UpdateError::io("create", dir))?;
        }
        let tmp = self.state_path.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(state).expect("state serializes"))
            .map_err(UpdateError::io("write", &tmp))?;
        fs::rename(&tmp, &self.state_path).map_err(UpdateError::io("write", &self.state_path))
    }

    /// Replaces the installed executable with `staged`. The caller restarts the app.
    pub fn apply(&self, staged: &Path, from: &Version, to: &Version) -> Result<()> {
        let backup = self.backup_path();
        if backup.exists() {
            fs::remove_file(&backup).map_err(UpdateError::io("remove old backup", &backup))?;
        }
        fs::rename(&self.exe, &backup).map_err(|e| match e.kind() {
            std::io::ErrorKind::PermissionDenied => UpdateError::Invalid(format!(
                "Ember Code can't replace {} (no write permission). Download the update from the release page instead.",
                self.exe.display()
            )),
            _ => UpdateError::io("move aside", &self.exe)(e),
        })?;
        // Copy rather than rename: the staging folder may be on another drive.
        if let Err(e) = fs::copy(staged, &self.exe) {
            let _ = fs::remove_file(&self.exe);
            let _ = fs::rename(&backup, &self.exe);
            return Err(UpdateError::io("install", &self.exe)(e));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.exe, fs::Permissions::from_mode(0o755));
        }
        let pending = Pending { version: to.clone(), from_version: from.clone(), backup, attempts: 0 };
        self.save(&State { pending: Some(pending), notice: None })?;
        let _ = fs::remove_file(staged);
        Ok(())
    }

    /// Call once, early in `main`, before opening any window.
    pub fn startup(&self, running: &Version) -> Startup {
        let mut state = self.load();
        if let Some(notice) = state.notice.take() {
            let _ = self.save(&state);
            return Startup::Notice(notice);
        }
        let Some(pending) = state.pending.as_mut() else {
            self.cleanup_leftovers();
            return Startup::Normal;
        };
        if &pending.version != running {
            // An older copy was started some other way; leave the pending update alone.
            return Startup::Normal;
        }
        pending.attempts += 1;
        if pending.attempts <= MAX_ATTEMPTS {
            let from = pending.from_version.clone();
            let first = pending.attempts == 1;
            let _ = self.save(&state);
            return if first { Startup::JustUpdated { from } } else { Startup::Normal };
        }
        // Too many launches without becoming healthy: restore the previous version.
        let pending = state.pending.take().expect("checked above");
        let failed = sibling(&self.exe, ".failed");
        let _ = fs::remove_file(&failed);
        if fs::rename(&self.exe, &failed).is_err() || fs::rename(&pending.backup, &self.exe).is_err() {
            // Can't roll back (e.g. permissions). Keep running; don't loop forever.
            let _ = self.save(&State::default());
            return Startup::Normal;
        }
        state.notice = Some(Notice::RolledBack { failed: pending.version, restored: pending.from_version });
        let _ = self.save(&state);
        Startup::Relaunch { exe: self.exe.clone() }
    }

    /// The running version works: forget its pending entry and delete the backup.
    ///
    /// Does nothing while an update to a *different* version is pending — the
    /// old version quitting cleanly right after `apply` must not confirm the
    /// new one before it has ever started.
    pub fn mark_healthy(&self, running: &Version) {
        let mut state = self.load();
        match &state.pending {
            Some(p) if &p.version != running => return,
            Some(_) => {
                state.pending = None;
                let _ = self.save(&state);
            }
            None => {}
        }
        self.cleanup_leftovers();
    }

    fn cleanup_leftovers(&self) {
        let _ = fs::remove_file(self.backup_path());
        let _ = fs::remove_file(sibling(&self.exe, ".failed"));
    }
}

fn sibling(exe: &Path, suffix: &str) -> PathBuf {
    let mut name = exe.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    exe.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        s.parse().unwrap()
    }

    fn setup() -> (tempfile::TempDir, Installer, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("app").join("ember.exe");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(&exe, "v1").unwrap();
        let staged = dir.path().join("staged.exe");
        fs::write(&staged, "v2").unwrap();
        let inst = Installer::new(&dir.path().join("data"), exe);
        (dir, inst, staged)
    }

    #[test]
    fn apply_then_healthy_removes_backup() {
        let (_d, inst, staged) = setup();
        inst.apply(&staged, &v("0.1.0"), &v("0.2.0")).unwrap();
        assert_eq!(fs::read_to_string(inst.exe()).unwrap(), "v2");
        assert_eq!(fs::read_to_string(inst.backup_path()).unwrap(), "v1");
        assert!(!staged.exists());

        assert_eq!(inst.startup(&v("0.2.0")), Startup::JustUpdated { from: v("0.1.0") });
        inst.mark_healthy(&v("0.2.0"));
        assert!(!inst.backup_path().exists());
        assert_eq!(inst.startup(&v("0.2.0")), Startup::Normal);
    }

    #[test]
    fn repeated_failed_launches_roll_back_and_notify() {
        let (_d, inst, staged) = setup();
        inst.apply(&staged, &v("0.1.0"), &v("0.2.0")).unwrap();
        assert_eq!(inst.startup(&v("0.2.0")), Startup::JustUpdated { from: v("0.1.0") }); // crashed
        assert_eq!(inst.startup(&v("0.2.0")), Startup::Normal); // crashed again
        assert_eq!(inst.startup(&v("0.2.0")), Startup::Relaunch { exe: inst.exe().to_path_buf() });
        assert_eq!(fs::read_to_string(inst.exe()).unwrap(), "v1", "previous version restored");

        // The restored version is told what happened, once.
        let notice = Notice::RolledBack { failed: v("0.2.0"), restored: v("0.1.0") };
        assert_eq!(inst.startup(&v("0.1.0")), Startup::Notice(notice));
        assert_eq!(inst.startup(&v("0.1.0")), Startup::Normal);
        assert!(!sibling(inst.exe(), ".failed").exists(), "leftovers cleaned up");
    }

    #[test]
    fn old_version_quitting_does_not_confirm_the_new_one() {
        // Regression: "Restart to update" quits 0.1.0 cleanly right after apply.
        let (_d, inst, staged) = setup();
        inst.apply(&staged, &v("0.1.0"), &v("0.2.0")).unwrap();
        inst.mark_healthy(&v("0.1.0"));
        assert!(inst.backup_path().exists(), "backup must survive until 0.2.0 proves healthy");
        assert_eq!(inst.startup(&v("0.2.0")), Startup::JustUpdated { from: v("0.1.0") });
        assert_eq!(inst.startup(&v("0.2.0")), Startup::Normal);
        assert!(matches!(inst.startup(&v("0.2.0")), Startup::Relaunch { .. }), "rollback still armed");
    }

    #[test]
    fn failed_install_restores_original() {
        let (d, inst, _) = setup();
        let missing = d.path().join("does-not-exist.exe");
        assert!(inst.apply(&missing, &v("0.1.0"), &v("0.2.0")).is_err());
        assert_eq!(fs::read_to_string(inst.exe()).unwrap(), "v1");
        assert_eq!(inst.startup(&v("0.1.0")), Startup::Normal);
    }

    #[test]
    fn corrupt_state_file_is_ignored() {
        let (d, inst, _) = setup();
        fs::create_dir_all(d.path().join("data")).unwrap();
        fs::write(d.path().join("data/update-state.json"), "{not json").unwrap();
        assert_eq!(inst.startup(&v("0.1.0")), Startup::Normal);
    }

    #[cfg(windows)]
    #[test]
    fn can_replace_a_running_executable() {
        // The real-world case: the exe being replaced is the one running.
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("ping-copy.exe");
        let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        fs::copy(Path::new(&system).join(r"System32\PING.EXE"), &exe).unwrap();
        let mut child = std::process::Command::new(&exe)
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let staged = dir.path().join("new.exe");
        fs::write(&staged, "new build").unwrap();
        let inst = Installer::new(&dir.path().join("data"), exe.clone());
        let result = inst.apply(&staged, &v("0.1.0"), &v("0.2.0"));
        let _ = child.kill();
        let _ = child.wait();
        result.unwrap();
        assert_eq!(fs::read_to_string(&exe).unwrap(), "new build");
    }
}
