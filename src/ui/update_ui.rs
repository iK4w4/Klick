//! The update surface: a quiet banner when a newer release is
//! waiting, and one dialog that shows the release notes before
//! anything is downloaded. Installing only ever starts from the
//! dialog's Install button; the startup check only looks.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};

use egui::{Align, Id, Layout, RichText, Ui};

use super::{mini_button, mini_button_w, quiet_button, theme, widgets};
use crate::update::{self, NoteBlock, Release, UpdateProgress, UpdateStatus};

enum DialogAction {
    Install,
    Later(String),
    ViewRelease,
    CancelDownload,
    Close,
}

enum UpdateMsg {
    Checked(Result<Release, String>),
    Installed(Result<PathBuf, String>),
}

/// What the app shell must do after polling/rendering updates.
pub enum UpdateEvent {
    /// Download, verify, and swap finished: reopen this exe and
    /// close.
    Installed(PathBuf),
    /// The user pressed Install in the dialog. The shell checks
    /// the run state and calls `start_install`.
    InstallRequested,
    /// The user pressed Later on the banner or in the dialog:
    /// remember this version and stop asking about it.
    Dismissed(String),
}

/// Cancel-vs-install gate, shared with the install worker.
///
/// The polled status alone cannot guard exit: the worker can
/// pass its Installing callback (cancel still unset) and enter
/// the exe swap before the next poll folds that phase in, so
/// an exit landing in between saw a stale Downloading status,
/// set a plain cancel flag too late, and closed the process
/// mid-swap. This gate makes the two sides atomic instead:
/// exactly one of them wins the single transition out of OPEN.
/// The worker commits OPEN -> INSTALLING at the Installing
/// phase and only then swaps; exit (or Cancel download)
/// commits OPEN -> CANCELLED, after which the worker's commit
/// fails and it aborts before the swap. A peek at either side
/// would still race, so both go through the CAS.
#[derive(Debug)]
struct InstallGate {
    state: AtomicU8,
}

const GATE_OPEN: u8 = 0;
const GATE_CANCELLED: u8 = 1;
const GATE_INSTALLING: u8 = 2;

impl InstallGate {
    fn new() -> Self {
        Self {
            state: AtomicU8::new(GATE_OPEN),
        }
    }

    /// Back to OPEN. Only called when no worker can act on
    /// the gate: before a fresh install spawns, and once a
    /// worker's result has been received.
    fn reset(&self) {
        self.state.store(GATE_OPEN, Ordering::SeqCst);
    }

    fn cancelled(&self) -> bool {
        self.state.load(Ordering::SeqCst) == GATE_CANCELLED
    }

    /// Claim cancellation. True when the swap will not start
    /// (cancelled now, or already cancelled); false when the
    /// worker already committed to installing and the caller
    /// must refuse to exit.
    fn try_cancel(&self) -> bool {
        match self.state.compare_exchange(
            GATE_OPEN,
            GATE_CANCELLED,
            Ordering::SeqCst,
            Ordering::SeqCst,
        ) {
            Ok(_) => true,
            Err(state) => state == GATE_CANCELLED,
        }
    }

    /// Worker side, at the Installing phase: commit to the
    /// swap. False when exit/cancel claimed the gate first —
    /// abort before touching the exe.
    fn try_begin_install(&self) -> bool {
        match self.state.compare_exchange(
            GATE_OPEN,
            GATE_INSTALLING,
            Ordering::SeqCst,
            Ordering::SeqCst,
        ) {
            Ok(_) => true,
            Err(state) => state == GATE_INSTALLING,
        }
    }
}

pub struct UpdateUi {
    status: UpdateStatus,
    rx: Option<Receiver<UpdateMsg>>,
    progress: Arc<Mutex<Option<UpdateProgress>>>,
    gate: Arc<InstallGate>,
    manual: bool,
    dialog_open: bool,
    /// The dialog was open last frame / owes its default
    /// button keyboard focus. Opening the modal clears focus
    /// behind it; without this, keyboard users land nowhere
    /// and Space does nothing until they Tab.
    dialog_was_open: bool,
    dialog_focus_pending: bool,
    /// A version already swapped in by this copy: never offer to
    /// install it again (that would overwrite the rollback copy).
    installed_version: Option<String>,
    /// The release a check already found, held across a
    /// re-check: a failed re-check (offline a minute later)
    /// must not throw away a known, installable update.
    known_available: Option<Release>,
}

impl Default for UpdateUi {
    fn default() -> Self {
        Self {
            status: UpdateStatus::Idle,
            rx: None,
            progress: Arc::new(Mutex::new(None)),
            gate: Arc::new(InstallGate::new()),
            manual: false,
            dialog_open: false,
            dialog_was_open: false,
            dialog_focus_pending: false,
            installed_version: None,
            known_available: None,
        }
    }
}

impl UpdateUi {
    pub fn status(&self) -> &UpdateStatus {
        &self.status
    }

    /// Snapshot tests drive the banner/dialog states directly.
    #[cfg(test)]
    pub fn set_status_for_test(&mut self, status: UpdateStatus, dialog_open: bool) {
        self.status = status;
        self.dialog_open = dialog_open;
        self.manual = true;
    }

    /// The swap landed and the shell is reopening the new exe:
    /// leave the busy state so the exit guard (which refuses
    /// quitting mid-swap) does not refuse this exit too.
    pub fn finish_install(&mut self) {
        self.status = UpdateStatus::Idle;
        self.dialog_open = false;
        // The swap is done: the gate must not refuse the
        // exit that reopens the new exe.
        self.gate.reset();
    }

    pub fn open_dialog(&mut self) {
        self.dialog_open = true;
    }

    /// Ask a running download to stop at the next chunk. The
    /// worker removes anything it staged before reporting
    /// back. Once the worker has committed to installing
    /// this is a no-op: the swap finishes instead.
    pub fn cancel_download(&self) {
        self.gate.try_cancel();
    }

    /// Claim cancellation for an exit (quit, X-close that
    /// really exits, restart as administrator). True means
    /// no swap can start and exiting is safe; false means
    /// the worker already committed to installing — refuse
    /// the exit and let the swap finish.
    pub fn cancel_for_exit(&self) -> bool {
        self.gate.try_cancel()
    }

    pub fn start_check(&mut self, ctx: &egui::Context, manual: bool) {
        if self.status.busy() {
            if manual {
                // Promote an auto-check the user just asked
                // about: its answer (even failure) must show.
                if matches!(self.status, UpdateStatus::Checking) {
                    self.manual = true;
                }
                self.dialog_open = true;
            }
            return;
        }
        self.prepare_check(manual);
        let (tx, rx) = channel();
        self.rx = Some(rx);
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("klick-update-check".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(update::check_latest)
                    .unwrap_or_else(|_| Err("the update check stopped without finishing".into()));
                let _ = tx.send(UpdateMsg::Checked(result));
                ctx.request_repaint();
            });
        if spawned.is_err() {
            self.rx = None;
            self.on_check_failed("the update check could not start".into());
        }
    }

    /// Enter the checking state, holding any release an
    /// earlier check already found.
    fn prepare_check(&mut self, manual: bool) {
        self.manual = manual;
        if manual {
            self.dialog_open = true;
        }
        if let UpdateStatus::Available(release) = &self.status {
            self.known_available = Some(release.clone());
        }
        self.status = UpdateStatus::Checking;
    }

    /// Enter the Available state. A dialog already open
    /// (manual check: its Close button consumed the opening
    /// focus) owes its safe-default Later button focus
    /// again, or keyboard users land nowhere.
    fn enter_available(&mut self, release: Release) {
        self.status = UpdateStatus::Available(release);
        if self.dialog_open {
            self.dialog_focus_pending = true;
        }
    }

    /// A check failed. A release already known stays known
    /// and installable — the failure is logged, not traded
    /// for the update. With nothing known, a manual check
    /// answers plainly and an auto-check stays silent.
    fn on_check_failed(&mut self, error: String) {
        if let Some(release) = self.known_available.take() {
            crate::diag::log(&format!("Klick: update re-check: {error}"));
            self.enter_available(release);
        } else if self.manual {
            self.status = UpdateStatus::Failed(error);
        } else {
            crate::diag::log(&format!("Klick: update check: {error}"));
            self.status = UpdateStatus::Idle;
        }
    }

    /// Start downloading the offered release. The shell has
    /// already checked that no click run is live; the worker
    /// claims the exe again right before the swap, because a
    /// run can start by hotkey while the download is in flight.
    pub fn start_install(
        &mut self,
        ctx: &egui::Context,
        claim_install: Arc<dyn Fn() -> bool + Send + Sync>,
        release_install: Arc<dyn Fn() + Send + Sync>,
    ) {
        let Some(release) = self.status.release().cloned() else {
            return;
        };
        if self.status.busy() || self.installed_version.as_deref() == Some(&release.version) {
            return;
        }
        self.gate.reset();
        if let Ok(mut slot) = self.progress.lock() {
            *slot = None;
        }
        self.status = UpdateStatus::Downloading {
            total: release.asset.as_ref().map_or(0, |a| a.size),
            done: 0,
            release: release.clone(),
        };
        let (tx, rx) = channel();
        self.rx = Some(rx);
        let gate = self.gate.clone();
        let progress = self.progress.clone();
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("klick-update-install".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    update::download_and_install_progress(
                        &release,
                        &mut |phase| {
                            let installing = matches!(phase, UpdateProgress::Installing);
                            if let Ok(mut slot) = progress.lock() {
                                *slot = Some(phase);
                            }
                            ctx.request_repaint();
                            // Installing commits through the
                            // gate (see InstallGate): if exit
                            // claimed cancellation first, this
                            // fails and the worker aborts
                            // before the swap.
                            if installing {
                                gate.try_begin_install()
                            } else {
                                !gate.cancelled()
                            }
                        },
                        &|| claim_install(),
                    )
                }))
                .unwrap_or_else(|_| Err("the update stopped without finishing".into()));
                // Whatever happened, runs may start again: the
                // swap is done or never landed.
                release_install();
                let _ = tx.send(UpdateMsg::Installed(result));
                ctx.request_repaint();
            });
        if spawned.is_err() {
            self.rx = None;
            self.status = UpdateStatus::Failed("the update could not start".into());
        }
    }

    /// Fold worker results and progress into the status. Returns
    /// an event when the shell must act (reopen after install).
    pub fn poll(&mut self) -> Option<UpdateEvent> {
        // Take, never copy: a stale phase left in the slot
        // resurrected a phantom download after cancel/failure,
        // busy forever with no worker behind it.
        let phase = self.progress.lock().ok().and_then(|mut slot| slot.take());
        {
            if let Some(phase) = phase {
                if let Some(release) = self.status.release().cloned() {
                    self.status = match phase {
                        UpdateProgress::Downloading { done, total } => UpdateStatus::Downloading {
                            release,
                            done: done.min(total),
                            total,
                        },
                        UpdateProgress::Verifying => UpdateStatus::Verifying { release },
                        UpdateProgress::Installing => UpdateStatus::Installing { release },
                    };
                }
            }
        }
        let rx = self.rx.as_ref()?;
        match rx.try_recv() {
            Ok(UpdateMsg::Checked(Ok(release))) => {
                self.rx = None;
                if update::update_offered(&release, update::CURRENT_VERSION)
                    && self.installed_version.as_deref() != Some(&release.version)
                {
                    self.known_available = Some(release.clone());
                    self.enter_available(release);
                } else {
                    self.known_available = None;
                    self.status = UpdateStatus::UpToDate;
                }
                None
            }
            Ok(UpdateMsg::Checked(Err(error))) => {
                self.rx = None;
                self.on_check_failed(error);
                None
            }
            Ok(UpdateMsg::Installed(Ok(exe))) => {
                self.rx = None;
                if let Some(release) = self.status.release() {
                    self.installed_version = Some(release.version.clone());
                }
                Some(UpdateEvent::Installed(exe))
            }
            Ok(UpdateMsg::Installed(Err(error))) => {
                self.rx = None;
                // The worker is done; its gate claim (cancelled
                // or a swap that failed) must not block exit
                // or the next attempt.
                self.gate.reset();
                if error == "cancelled" {
                    if let Some(release) = self.status.release().cloned() {
                        self.enter_available(release);
                    }
                } else {
                    self.status = UpdateStatus::Failed(error);
                    self.dialog_open = true;
                }
                None
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.rx = None;
                self.gate.reset();
                if self.status.busy() {
                    self.status =
                        UpdateStatus::Failed("the update stopped without finishing".into());
                }
                None
            }
        }
    }

    fn available_version(&self) -> Option<&str> {
        match &self.status {
            UpdateStatus::Available(r) => Some(&r.version),
            _ => None,
        }
    }

    /// The quiet banner under the header, while a newer release
    /// waits and this version was not dismissed with Later.
    /// `suppressed` yields the strip to the capture notice and
    /// the admin warning, which own that spot when they show.
    pub fn banner(
        &mut self,
        ctx: &egui::Context,
        dark: bool,
        window_w: f32,
        dismissed: &str,
        checks_enabled: bool,
        suppressed: bool,
    ) -> Option<UpdateEvent> {
        if self.dialog_open
            || suppressed
            || !update::update_banner_visible(
                self.available_version(),
                dismissed,
                checks_enabled,
                self.manual,
            )
        {
            return None;
        }
        let version = self.available_version()?.to_string();
        let mut action = None;
        egui::Area::new(Id::unique("kc_update_banner"))
            .order(egui::Order::Foreground)
            // Edges on the panel grid, same strip as the capture
            // notice and the admin warning.
            .anchor(egui::Align2::LEFT_TOP, egui::vec2(16.0, 66.0))
            .show(ctx, |ui| {
                ui.set_width((window_w - 32.0).max(200.0));
                egui::Frame::new()
                    .fill(theme::accent_soft(dark))
                    .stroke(egui::Stroke::new(
                        1.0,
                        theme::accent2(dark).gamma_multiply(0.55),
                    ))
                    .corner_radius(16.0)
                    .shadow(theme::panel_shadow(dark))
                    .inner_margin(egui::Margin::symmetric(18, 12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            let text = format!("Klick {version} is available");
                            // Text takes exactly what the two
                            // buttons leave: a fixed reserve with
                            // an 80pt floor pushed Later past
                            // the banner edge at clamped widths.
                            let btn_w = |ui: &Ui, label: &str| {
                                widgets::ink_width(
                                    ui.painter(),
                                    label,
                                    egui::FontId::new(12.5, egui::FontFamily::Name("bold".into())),
                                ) + 28.0
                            };
                            let view_w = btn_w(ui, "View changes");
                            let later_w = btn_w(ui, "Later");
                            let text_w = (ui.available_width() - view_w - 8.0 - later_w).max(40.0);
                            ui.allocate_ui_with_layout(
                                egui::vec2(text_w, 34.0),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    ui.set_min_size(egui::vec2(text_w, 34.0));
                                    ui.set_max_width(text_w);
                                    ui.add(
                                        egui::Label::new(
                                            theme::bold(text, 12.5).color(theme::strong_text(dark)),
                                        )
                                        .truncate(),
                                    );
                                },
                            );
                            // Left-to-right, so Tab reaches View
                            // changes before Later, as painted
                            // (right-to-left registered Later
                            // first). The text allocation above
                            // already leaves exactly the buttons'
                            // room, so no spacer is needed.
                            ui.spacing_mut().item_spacing.x = 0.0;
                            ui.add_space((ui.available_width() - view_w - 8.0 - later_w).max(0.0));
                            if quiet_button(ui, dark, "View changes", true, None, None, true)
                                .clicked()
                            {
                                action = Some(DialogAction::ViewRelease);
                            }
                            ui.add_space(8.0);
                            if mini_button(ui, dark, "Later", true).clicked() {
                                action = Some(DialogAction::Later(version.clone()));
                            }
                        });
                    });
            });
        match action {
            Some(DialogAction::ViewRelease) => {
                self.dialog_open = true;
                None
            }
            Some(DialogAction::Later(v)) => Some(UpdateEvent::Dismissed(v)),
            _ => None,
        }
    }

    /// The notes dialog: what is new, then Install / Later.
    /// `block_reason` is shown instead of installing while a
    /// click run is live.
    pub fn dialog(
        &mut self,
        ctx: &egui::Context,
        dark: bool,
        block_reason: Option<&str>,
    ) -> Option<UpdateEvent> {
        if !self.dialog_open {
            self.dialog_was_open = false;
            self.dialog_focus_pending = false;
            return None;
        }
        // The Clicker tab published the test-pad rect earlier
        // this frame; the modal covers the pad, so a Left
        // Hold press landing on the dialog must not start a
        // run through the pad exception. Cleared every frame
        // the dialog is open; the pad republishes once it
        // closes.
        crate::hotkey::clear_pad_rect();
        if !self.dialog_was_open {
            self.dialog_focus_pending = true;
        }
        self.dialog_was_open = true;
        let status = self.status.clone();
        let screen = ctx.content_rect();
        let width = 560.0_f32.min((screen.width() - 32.0).max(280.0));
        // egui::Modal, not hand-rolled Areas: a nested Area
        // sizing pass can freeze the dialog frame. The
        // default_size seed stops the area sticking at egui's
        // default height with the buttons below the fold.
        let area = egui::Modal::default_area(Id::unique("kc_update_dialog"))
            .default_size(egui::vec2(width, (screen.height() - 32.0).max(120.0)));
        let resp = egui::Modal::new(Id::unique("kc_update_dialog"))
            .area(area)
            .backdrop_color(egui::Color32::from_black_alpha(110))
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                ui.set_width(width);
                egui::Frame::new()
                    .fill(theme::raised_fill(dark))
                    .stroke(egui::Stroke::new(1.0, theme::glass_border(dark)))
                    .corner_radius(16.0)
                    .shadow(theme::panel_shadow(dark))
                    .inner_margin(egui::Margin::symmetric(20, 16))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        dialog_body(
                            ui,
                            dark,
                            &status,
                            block_reason,
                            &mut self.dialog_focus_pending,
                        )
                    })
                    .inner
            });
        let should_close = resp.should_close();
        let mut action = resp.inner;
        if should_close && !self.status.busy() && action.is_none() {
            action = Some(DialogAction::Close);
        }
        match action {
            Some(DialogAction::Install) => Some(UpdateEvent::InstallRequested),
            Some(DialogAction::Later(v)) => {
                self.dialog_open = false;
                Some(UpdateEvent::Dismissed(v))
            }
            Some(DialogAction::CancelDownload) => {
                self.cancel_download();
                None
            }
            Some(DialogAction::Close) => {
                self.dialog_open = false;
                None
            }
            // View release leaves the dialog up.
            Some(DialogAction::ViewRelease) | None => None,
        }
    }
}

fn dialog_body(
    ui: &mut Ui,
    dark: bool,
    status: &UpdateStatus,
    block_reason: Option<&str>,
    focus_pending: &mut bool,
) -> Option<DialogAction> {
    let mut action = None;
    match status {
        UpdateStatus::Available(release)
        | UpdateStatus::Downloading { release, .. }
        | UpdateStatus::Verifying { release }
        | UpdateStatus::Installing { release } => {
            ui.label(
                theme::bold(format!("Klick {} is available", release.version), 15.0)
                    .color(theme::strong_text(dark)),
            );
            ui.add_space(4.0);
            widgets::hint(
                ui,
                dark,
                &format!(
                    "You have {}. Your settings and profiles are not changed by an update.",
                    update::CURRENT_VERSION
                ),
            );
            ui.add_space(10.0);
            // Notes shrink with a work-area-clamped window:
            // a fixed 300 pushed the Install/Later row below
            // the fold under ~470pt of height. The reserve
            // covers title, hint, status line, buttons and
            // the frame margins.
            let notes_h = (ui.ctx().content_rect().height() - 280.0).clamp(70.0, 300.0);
            egui::ScrollArea::vertical()
                .id_salt("kc_update_notes")
                .max_height(notes_h)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    notes(ui, dark, &release.notes);
                });
            ui.add_space(10.0);
            if let UpdateStatus::Downloading { done, total, .. } = status {
                let frac = if *total > 0 {
                    (*done as f32 / *total as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                widgets::progress_bar(ui, dark, frac);
                ui.add_space(6.0);
            }
            // The Available label repeats the title; only the
            // busy phases need their line here.
            if status.busy() {
                ui.label(
                    RichText::new(status.label())
                        .size(12.5)
                        .color(theme::strong_text(dark)),
                );
            }
            if matches!(status, UpdateStatus::Available(_)) {
                ui.add_space(4.0);
                if let Some(reason) = block_reason {
                    ui.add(
                        egui::Label::new(RichText::new(reason).size(11.5).color(theme::warn(dark)))
                            .wrap(),
                    );
                } else if let Some(block) = release
                    .asset
                    .as_ref()
                    .and_then(update::asset_install_block)
                    .or_else(|| {
                        release.asset.is_none().then(|| {
                            "This release has no Klick.exe to install here. Use View release to download it by hand."
                                .to_string()
                        })
                    })
                {
                    ui.add(
                        egui::Label::new(
                            RichText::new(block).size(11.5).color(theme::warn(dark)),
                        )
                        .wrap(),
                    );
                } else {
                    widgets::hint(
                        ui,
                        dark,
                        "Installing downloads the new version, checks it, and reopens Klick. Nothing installs without this click.",
                    );
                }
            }
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let busy = status.busy();
                if busy {
                    // Cancel only while bytes are moving: once
                    // verifying/installing starts it finishes in
                    // seconds, and a dead Cancel button would lie.
                    if matches!(status, UpdateStatus::Downloading { .. }) {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let resp = mini_button(ui, dark, "Cancel download", true);
                            if *focus_pending {
                                resp.request_focus();
                                *focus_pending = false;
                            }
                            if resp.clicked() {
                                action = Some(DialogAction::CancelDownload);
                            }
                        });
                    }
                } else {
                    let can_install = release
                        .asset
                        .as_ref()
                        .is_some_and(update::asset_installable)
                        && block_reason.is_none();
                    // Left-to-right with a computed spacer, so
                    // Tab order matches the painted View
                    // release / Later / Install update
                    // (right-to-left registered Install first).
                    let btn_w = |ui: &Ui, label: &str| {
                        widgets::ink_width(
                            ui.painter(),
                            label,
                            egui::FontId::new(12.5, egui::FontFamily::Name("bold".into())),
                        ) + 28.0
                    };
                    // At a clamped width the three natural
                    // widths overflow the dialog and Install
                    // painted past its edge; scale all three
                    // down together (labels shrink to fit).
                    let avail = ui.available_width();
                    let natural = [
                        btn_w(ui, "View release"),
                        btn_w(ui, "Later"),
                        btn_w(ui, "Install update"),
                    ];
                    let scale = ((avail - 16.0) / natural.iter().sum::<f32>()).min(1.0);
                    let view_w = natural[0] * scale;
                    let later_w = natural[1] * scale;
                    let install_w = natural[2] * scale;
                    ui.spacing_mut().item_spacing.x = 0.0;
                    if mini_button_w(ui, dark, "View release", view_w).clicked() {
                        ui.ctx()
                            .open_url(egui::OpenUrl::new_tab(release.html_url.clone()));
                        action = Some(DialogAction::ViewRelease);
                    }
                    ui.add_space((ui.available_width() - later_w - 8.0 - install_w).max(0.0));
                    let later = mini_button_w(ui, dark, "Later", later_w);
                    if *focus_pending {
                        // Safe default: Later, not Install.
                        later.request_focus();
                        *focus_pending = false;
                    }
                    if later.clicked() {
                        action = Some(DialogAction::Later(release.version.clone()));
                    }
                    ui.add_space(8.0);
                    if quiet_button(
                        ui,
                        dark,
                        "Install update",
                        can_install,
                        Some(install_w),
                        None,
                        true,
                    )
                    .clicked()
                    {
                        action = Some(DialogAction::Install);
                    }
                }
            });
        }
        _ => {
            ui.label(theme::bold("Updates", 15.0).color(theme::strong_text(dark)));
            ui.add_space(6.0);
            ui.add(
                egui::Label::new(
                    RichText::new(status.label())
                        .size(12.5)
                        .color(theme::strong_text(dark)),
                )
                .wrap(),
            );
            if matches!(status, UpdateStatus::Failed(_)) {
                ui.add_space(4.0);
                widgets::hint(
                    ui,
                    dark,
                    "Your settings and profiles were not changed. Support: @AskKawaBot",
                );
            }
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let resp = mini_button(ui, dark, "Close", true);
                    if *focus_pending {
                        resp.request_focus();
                        *focus_pending = false;
                    }
                    if resp.clicked() {
                        action = Some(DialogAction::Close);
                    }
                });
            });
        }
    }
    action
}

/// Release notes as styled blocks; markup never shows raw.
fn notes(ui: &mut Ui, dark: bool, text: &str) {
    let blocks = update::parse_notes(text);
    if blocks.is_empty() {
        widgets::hint(ui, dark, "No release notes were published.");
        return;
    }
    for block in &blocks {
        match block {
            NoteBlock::Heading(t) => {
                ui.add_space(6.0);
                ui.add(
                    egui::Label::new(theme::bold(t.clone(), 13.5).color(theme::strong_text(dark)))
                        .wrap(),
                );
                ui.add_space(2.0);
            }
            NoteBlock::Section(t) => {
                ui.add_space(6.0);
                ui.add(
                    egui::Label::new(theme::bold(t.clone(), 12.5).color(theme::accent_text(dark)))
                        .wrap(),
                );
                ui.add_space(2.0);
            }
            NoteBlock::Bullet(spans) | NoteBlock::Para(spans) => {
                let bullet = matches!(block, NoteBlock::Bullet(_));
                let mut job = egui::text::LayoutJob::default();
                job.wrap.max_width = ui.available_width().max(80.0);
                if bullet {
                    job.append(
                        "•  ",
                        0.0,
                        egui::TextFormat {
                            font_id: egui::FontId::new(12.5, egui::FontFamily::Proportional),
                            color: theme::accent_text(dark),
                            ..Default::default()
                        },
                    );
                }
                for span in spans {
                    let font = if span.bold {
                        egui::FontId::new(12.5, egui::FontFamily::Name("bold".into()))
                    } else {
                        egui::FontId::new(12.5, egui::FontFamily::Proportional)
                    };
                    job.append(
                        &span.text,
                        0.0,
                        egui::TextFormat {
                            font_id: font,
                            color: theme::strong_text(dark),
                            ..Default::default()
                        },
                    );
                }
                let galley = ui.painter().layout_job(job);
                let (rect, _) = ui.allocate_exact_size(galley.size(), egui::Sense::hover());
                ui.painter()
                    .galley(rect.min, galley, theme::strong_text(dark));
                ui.add_space(3.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(version: &str) -> Release {
        Release {
            version: version.into(),
            notes: String::new(),
            html_url: update::RELEASES_PAGE.into(),
            asset: None,
            draft: false,
            prerelease: false,
        }
    }

    #[test]
    fn failed_recheck_keeps_the_known_update() {
        // A manual re-check that fails (offline) must not
        // throw away the update an earlier check found.
        let mut ui = UpdateUi {
            status: UpdateStatus::Available(release("9.9.9")),
            ..Default::default()
        };
        ui.prepare_check(true);
        assert!(matches!(ui.status, UpdateStatus::Checking));
        ui.on_check_failed("no answer from GitHub (offline?)".into());
        match &ui.status {
            UpdateStatus::Available(r) => assert_eq!(r.version, "9.9.9"),
            other => panic!("known update lost: {other:?}"),
        }
    }

    #[test]
    fn install_gate_lets_exactly_one_side_win() {
        // Exit claims first: the worker's Installing commit
        // fails, so it aborts before the swap.
        let gate = InstallGate::new();
        assert!(gate.try_cancel());
        assert!(gate.try_cancel(), "cancel is idempotent");
        assert!(gate.cancelled());
        assert!(!gate.try_begin_install());
        // Worker commits first: exit must refuse, however
        // stale the polled status still looks.
        let gate = InstallGate::new();
        assert!(gate.try_begin_install());
        assert!(gate.try_begin_install(), "commit is idempotent");
        assert!(!gate.cancelled());
        assert!(!gate.try_cancel());
        // Reset (worker result received / fresh attempt)
        // reopens the gate for the next round.
        gate.reset();
        assert!(gate.try_cancel());
        gate.reset();
        assert!(gate.try_begin_install());
    }

    #[test]
    fn available_rearms_dialog_focus() {
        // Manual check: the dialog opens on Checking and its
        // Close button consumes the opening focus. Available
        // arriving must owe Later focus again.
        let mut ui = UpdateUi {
            status: UpdateStatus::Checking,
            dialog_open: true,
            dialog_focus_pending: false,
            ..Default::default()
        };
        ui.enter_available(release("9.9.9"));
        assert!(matches!(ui.status, UpdateStatus::Available(_)));
        assert!(ui.dialog_focus_pending);
        // Dialog closed (auto-check): opening it later arms
        // focus through the normal open path, not here.
        let mut ui = UpdateUi::default();
        ui.enter_available(release("9.9.9"));
        assert!(!ui.dialog_focus_pending);
    }

    #[test]
    fn failed_check_without_a_known_update_still_answers() {
        let mut ui = UpdateUi::default();
        ui.prepare_check(true);
        ui.on_check_failed("no answer from GitHub (offline?)".into());
        assert!(matches!(ui.status, UpdateStatus::Failed(_)));
        // Auto-check with nothing known stays silent.
        let mut ui = UpdateUi::default();
        ui.prepare_check(false);
        ui.on_check_failed("no answer from GitHub (offline?)".into());
        assert!(matches!(ui.status, UpdateStatus::Idle));
    }
}
