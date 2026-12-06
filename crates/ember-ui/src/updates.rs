//! In-app update state, driven by `ember-updater` on background threads.
//!
//! Checks 10 s after launch and every 6 h, honouring `update.channel` and
//! `update.auto_download`. Nothing installs or restarts without the user
//! clicking *Restart to Update*.

use crate::theme::ActiveTheme;
use ember_settings::UpdateChannel;
use ember_updater::{Channel, Offer, Startup, Updater};
use gpui::{AppContext, Context, EventEmitter, SharedString, Task};
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

/// Running this long counts as a successful start of a freshly installed
/// update; the first check happens at the same time.
const STARTUP_DELAY: Duration = Duration::from_secs(10);
const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Clone, Debug)]
pub enum UpdateStatus {
    Idle,
    Checking,
    UpToDate,
    Available(Offer),
    Downloading {
        offer: Offer,
        received: u64,
        total: u64,
    },
    Ready {
        offer: Offer,
        staged: PathBuf,
    },
    /// The last automatic check failed (offline, rate limited…); retried later.
    Failed,
}

pub struct UpdatesNotice {
    pub message: SharedString,
    pub is_error: bool,
}

pub struct Updates {
    updater: Option<Arc<Updater>>,
    pub status: UpdateStatus,
    cancel: Arc<AtomicBool>,
    _scheduler: Task<()>,
    _on_quit: gpui::Subscription,
}

impl EventEmitter<UpdatesNotice> for Updates {}

/// Runs before any window opens (official builds only): counts launch
/// attempts of a fresh update and rolls back if it keeps failing. On rollback
/// this restarts into the restored version and never returns.
pub fn early_startup(args: &[OsString]) -> Option<Startup> {
    if !ember_updater::is_official_build() {
        return None;
    }
    let updater = Updater::new(ember_settings::data_dir()?);
    let installer = updater.installer().ok()?;
    match installer.startup(updater.current()) {
        Startup::Relaunch { exe } => {
            if std::process::Command::new(&exe).args(args).spawn().is_ok() {
                std::process::exit(0);
            }
            None
        }
        other => Some(other),
    }
}

pub fn startup_message(startup: &Startup) -> Option<(String, bool)> {
    let v = ember_updater::current_version();
    match startup {
        Startup::JustUpdated { from } => Some((format!("Ember Code was updated to {v} (from {from})."), false)),
        Startup::Notice(ember_updater::Notice::RolledBack { failed, restored }) => Some((
            format!(
                "Ember Code {failed} didn't start correctly, so {restored} was restored. Please report this on GitHub."
            ),
            true,
        )),
        _ => None,
    }
}

impl Updates {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let updater = ember_settings::data_dir().map(|d| Arc::new(Updater::new(d)));
        let scheduler = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STARTUP_DELAY).await;
            if this.update(cx, |this, _| this.mark_healthy()).is_err() {
                return;
            }
            loop {
                if this.update(cx, |this, cx| this.check(false, cx)).is_err() {
                    return;
                }
                cx.background_executor().timer(CHECK_INTERVAL).await;
            }
        });
        // A clean quit also proves the new version works.
        let on_quit = cx.on_app_quit(|this, _| {
            this.mark_healthy();
            async {}
        });
        Self { updater, status: UpdateStatus::Idle, cancel: Arc::default(), _scheduler: scheduler, _on_quit: on_quit }
    }

    fn notice(&self, message: impl Into<SharedString>, is_error: bool, cx: &mut Context<Self>) {
        cx.emit(UpdatesNotice { message: message.into(), is_error });
    }

    /// Confirms a freshly installed update (also called on a clean quit).
    pub fn mark_healthy(&self) {
        if !ember_updater::is_official_build() {
            return;
        }
        if let Some(u) = &self.updater
            && let Ok(installer) = u.installer()
        {
            installer.mark_healthy(u.current());
        }
    }

    pub fn current_version(&self) -> String {
        ember_updater::current_version().to_string()
    }

    pub fn check(&mut self, manual: bool, cx: &mut Context<Self>) {
        let settings = cx.settings().update.clone();
        let channel = match settings.channel {
            UpdateChannel::Stable => Channel::Stable,
            UpdateChannel::Preview => Channel::Preview,
            UpdateChannel::None => {
                if manual {
                    self.notice("Update checks are turned off (update.channel = \"none\").", false, cx);
                }
                return;
            }
        };
        match &self.status {
            UpdateStatus::Checking | UpdateStatus::Downloading { .. } => return,
            UpdateStatus::Ready { offer, .. } => {
                if manual {
                    let msg =
                        format!("Ember Code {} is ready. Use \"Restart to Update\" to install it.", offer.version);
                    self.notice(msg, false, cx);
                }
                return;
            }
            _ => {}
        }
        let Some(updater) = self.updater.clone() else {
            if manual {
                self.notice("Can't check for updates: no data folder for this user.", true, cx);
            }
            return;
        };
        if let Some(reason) = updater.disabled_reason() {
            if manual {
                let msg = format!("Ember Code {} can't update itself: {reason}.", self.current_version());
                self.notice(msg, false, cx);
            }
            return;
        }
        self.status = UpdateStatus::Checking;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { updater.check(channel) }).await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(r) => {
                        if manual {
                            for skipped in &r.skipped {
                                this.notice(format!("Skipped release {skipped}"), true, cx);
                            }
                        }
                        match r.offer {
                            Some(offer) => {
                                this.notice(format!("Ember Code {} is available.", offer.version), false, cx);
                                this.status = UpdateStatus::Available(offer);
                                if settings.auto_download {
                                    this.download(cx);
                                }
                            }
                            None => {
                                this.status = UpdateStatus::UpToDate;
                                if manual {
                                    let msg = format!("Ember Code is up to date ({}).", this.current_version());
                                    this.notice(msg, false, cx);
                                }
                            }
                        }
                    }
                    Err(e) => {
                        // Background checks fail quietly (offline is normal); manual ones say why.
                        if manual {
                            this.notice(format!("Update check failed: {e}"), true, cx);
                        }
                        this.status = UpdateStatus::Failed;
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn download(&mut self, cx: &mut Context<Self>) {
        let UpdateStatus::Available(offer) = &self.status else { return };
        let Some(updater) = self.updater.clone() else { return };
        let offer = offer.clone();
        let total = offer.asset.size;
        self.status = UpdateStatus::Downloading { offer: offer.clone(), received: 0, total };
        self.cancel.store(false, Ordering::Relaxed);
        let cancel = self.cancel.clone();
        let received = Arc::new(AtomicU64::new(0));
        cx.notify();

        // Repaint progress a few times per second while the download runs.
        let progress = received.clone();
        let ticker = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                let ok = this.update(cx, |this, cx| {
                    if let UpdateStatus::Downloading { received, .. } = &mut this.status {
                        *received = progress.load(Ordering::Relaxed);
                        cx.notify();
                    }
                });
                if ok.is_err() {
                    return;
                }
            }
        });

        cx.spawn(async move |this, cx| {
            let offer_bg = offer.clone();
            let result = cx
                .background_spawn(async move {
                    updater.download(&offer_bg, &cancel, &mut |got, _| received.store(got, Ordering::Relaxed))
                })
                .await;
            drop(ticker);
            this.update(cx, |this, cx| {
                match result {
                    Ok(staged) => {
                        let msg = format!("Ember Code {} is ready. Restart to update.", offer.version);
                        this.status = UpdateStatus::Ready { offer, staged };
                        this.notice(msg, false, cx);
                    }
                    Err(ember_updater::UpdateError::Cancelled) => this.status = UpdateStatus::Available(offer),
                    Err(e) => {
                        this.notice(format!("Downloading the update failed: {e}"), true, cx);
                        this.status = UpdateStatus::Available(offer);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Installs the staged update, starts the new version with `args`, and quits.
    pub fn install_and_restart(&mut self, args: Vec<OsString>, cx: &mut Context<Self>) {
        let UpdateStatus::Ready { offer, staged } = &self.status else {
            self.notice("No update has been downloaded yet.", false, cx);
            return;
        };
        let Some(updater) = self.updater.clone() else { return };
        let installer = match updater.installer() {
            Ok(i) => i,
            Err(e) => return self.notice(format!("Can't install the update: {e}"), true, cx),
        };
        if let Err(e) = installer.apply(staged, updater.current(), &offer.version) {
            return self.notice(format!("Installing the update failed: {e}"), true, cx);
        }
        match std::process::Command::new(installer.exe()).args(args).spawn() {
            Ok(_) => cx.quit(),
            Err(e) => self.notice(
                format!("The update is installed but Ember Code couldn't restart ({e}). Please start it again."),
                true,
                cx,
            ),
        }
    }

    pub fn release_url(&self) -> String {
        match &self.status {
            UpdateStatus::Available(o)
            | UpdateStatus::Downloading { offer: o, .. }
            | UpdateStatus::Ready { offer: o, .. } => o.release_url.clone(),
            _ => format!("https://github.com/{}/releases", ember_updater::REPOSITORY),
        }
    }
}
