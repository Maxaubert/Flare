//! The device panel's glue (issue #248, PR 4a and 4b): opening and closing it, `UiMsg::Device`, the person's input over
//! the picture, the effects the controller asks of the window (a pick, a panel whose device is gone, an opener), the
//! real simulator's install (the Xcode pick on a worker, the sim host made by the first device panel), the tab menu's
//! entry and the shutdown at quit. PR 5: the agent's `device.*` calls (`ctl_device_agent`), on the caller's own tab's
//! panel only (rule 1322), never in a tab whose session runs on another machine or that this Flare runs hidden for one
//! (rule 1323).

use std::collections::HashMap;
use std::sync::Arc;

use flare_surfaces::PanelKind;

use super::*;
use crate::device_ctl::{AgentCall, CHOOSE, DeviceMsg, Effect, REMOTE_WORDS, Woken};

impl AppCtl {
    /// The device panel follows the panels after the web panel did (`sync_panels`).
    pub(super) fn sync_device(&mut self, app: &AppWindow, front: Option<&str>) {
        let names: HashMap<String, String> = self
            .model
            .state
            .tabs
            .iter()
            .map(|t| t.id.clone())
            .zip(self.model.labels())
            .collect();
        let splitting = app.get_panel_splitting();
        let effects = self
            .device
            .update(&self.panels, front, splitting, names.clone());
        let changed = self.apply_device(effects);
        if changed {
            // A dropped panel or a new target: the panels sync again before the device pushes.
            self.panels.sync(app, front);
            // An agent call the first pass let go (a boot waiting on the list) may ask for its panel here: carried
            // out too, with one more sync, rather than dropped.
            let more = self.device.update(&self.panels, front, splitting, names);
            if self.apply_device(more) {
                self.panels.sync(app, front);
            }
        }
        self.device.push(app);
        self.sync_device_gate();
    }

    /// The control channel's device gate (PR 5): `hidden` is the window's "started hidden, not raised yet".
    pub fn set_device_gate(
        &mut self,
        gate: Arc<std::sync::atomic::AtomicBool>,
        hidden: std::rc::Rc<std::cell::Cell<bool>>,
    ) {
        self.device_gate = Some((gate, hidden));
        self.sync_device_gate();
    }

    /// Whether the window was started hidden (`--start-hidden`) and not raised yet (rule 301).
    pub(super) fn started_hidden(&self) -> bool {
        self.device_gate
            .as_ref()
            .is_some_and(|(_, hidden)| hidden.get())
    }

    /// The agent's device tools work here while the panel is offered with an Xcode and the window shows. A change is
    /// published (`device.changed`), so `flare-mcp` lists its tools again.
    fn sync_device_gate(&mut self) {
        use std::sync::atomic::Ordering;
        let Some((gate, hidden)) = &self.device_gate else {
            return;
        };
        let on = self.device.agent_offered() && !hidden.get();
        if gate.swap(on, Ordering::SeqCst) != on
            && let Some(events) = &self.ctl_events
        {
            events("device.changed", serde_json::json!({"on": on}), None);
        }
    }

    /// Does what the device controller asked; true when a panel changed.
    fn apply_device(&mut self, effects: Vec<Effect>) -> bool {
        let mut changed = false;
        for e in effects {
            match e {
                Effect::SetTarget { tab, target } => {
                    if self.panels.set_device_target(&tab, &target) {
                        changed = true;
                        self.panel_changed(&tab);
                    }
                }
                Effect::Drop(tab) => {
                    log::info!("a device panel's device no longer exists: the panel goes");
                    if self.panels.drop_device(&tab) {
                        changed = true;
                        self.panel_changed(&tab);
                    }
                }
                Effect::Close(tab) => {
                    if self.panels.close(&tab) {
                        changed = true;
                        self.panel_changed(&tab);
                    }
                }
                Effect::OpenUrl(url) => (self.deps.open_url)(&url),
                Effect::OpenXcode => match self.device.xcode_app() {
                    // The Xcode the pick chose, through Launch Services (`open`, never Simulator.app).
                    Some(app) if !self.deps.e2e => {
                        let mut c = std::process::Command::new("/usr/bin/open"); // sync-ok: spawned detached
                        c.arg(app);
                        crate::device_ctl::spawn_detached(c);
                    }
                    _ => log::info!("device panel: Open Xcode asked (no Xcode to open here)"),
                },
            }
        }
        changed
    }

    /// Opens the device panel on the tab: on `target` (`sim/<udid>`), or on the device list. False where the kind is
    /// not offered, for a closed tab, or a target that is no device's.
    pub(crate) fn device_open(&mut self, tab: &str, target: Option<&str>) -> bool {
        if !self.device.offered() || !self.is_shell_tab(tab) {
            return false;
        }
        let target = target.unwrap_or(CHOOSE);
        if !self.panels.show(tab, PanelKind::Device, target) {
            return false;
        }
        self.refresh();
        self.panel_changed(tab);
        true
    }

    /// A message for the device controller: its events, a boot's second, the Xcode pick. A ring frame alone only asks
    /// for a redraw (the notifier draws it, rule 1311); a change of the panel refreshes the window.
    pub(super) fn device_msg(&mut self, m: DeviceMsg) {
        match self.device.on_msg(m) {
            Woken::Refresh => self.refresh(),
            Woken::Redraw => {
                if let Some(app) = self.app() {
                    app.window().request_redraw();
                }
            }
            Woken::Indicators => {
                if let Some(app) = self.app() {
                    self.device.push_indicators(&app);
                }
            }
            Woken::Nothing => {}
        }
    }

    /// An agent's `device.*` call (PR 5): checked here against the tab (a local shell tab, its own panel), handed to
    /// the controller, which answers on `reply` now or later. `device_boot` opens the tab's device panel when it has
    /// none and shows the device it boots there.
    pub(super) fn ctl_device_agent(
        &mut self,
        op: crate::ctl_app::CtlOp,
        reply: crate::device_ctl::Reply,
    ) {
        use flare_ctl::{CtlError, code};
        let crate::ctl_app::CtlOp::DeviceAgent { tab, op, cancel } = op else {
            let _ = reply.send(Err(CtlError::new(code::INTERNAL, "not a device call")));
            return;
        };
        if cancel.is_set() {
            let _ = reply.send(Err(CtlError::new(
                code::UNAVAILABLE,
                "the caller went away",
            )));
            return;
        }
        if !self.is_shell_tab(&tab) {
            let _ = reply.send(Err(CtlError::new(code::NO_TAB, "that tab is closed")));
            return;
        }
        // Rule 1323: a tab whose session runs on another machine, or one a remote viewer follows here, boots nothing.
        let remote = self
            .model
            .state
            .tabs
            .iter()
            .any(|t| t.id == tab && t.remote.is_some())
            || self
                .remote_host
                .as_ref()
                .is_some_and(|h| h.is_followed(&tab));
        if remote {
            let _ = reply.send(Err(CtlError::new(code::UNAVAILABLE, REMOTE_WORDS)));
            return;
        }
        if !self.device.offered() {
            let _ = reply.send(Err(CtlError::new(
                code::UNAVAILABLE,
                "the device panel is not available in this Flare",
            )));
            return;
        }
        // A boot shows its device in the tab's own panel: one is opened (on the device list) when the tab has none.
        if matches!(op, crate::device_ctl::AgentReq::Boot { .. }) {
            let had = self
                .panels
                .device_panels()
                .into_iter()
                .find(|(t, ..)| *t == tab);
            let reopen = match had {
                Some((_, _, true)) => None,
                // A closed device panel opens again on its own device (the one the tab used last).
                Some((_, target, false)) => Some(target),
                None => Some(CHOOSE.to_string()),
            };
            if let Some(target) = reopen {
                if self.panels.show(&tab, PanelKind::Device, &target) {
                    self.panel_changed(&tab);
                }
                self.refresh();
            }
        }
        let label = crate::web_ctl::agent_label(self.agent_named(&tab));
        self.device.start_agent(AgentCall {
            tab,
            req: op,
            reply,
            cancel,
            label,
        });
        let effects = self.device.take_effects();
        self.apply_device(effects);
        self.refresh();
    }

    /// The device panel's ring frames, for the render notifier's weak slot.
    pub fn device_frames(
        &self,
    ) -> std::rc::Rc<std::cell::RefCell<crate::device_frames::DeviceFrames>> {
        self.device.frames()
    }

    /// The real sources: the iOS simulator (macOS on Apple silicon) and the Android emulator (Windows; macOS on Apple
    /// silicon). Under `--e2e` only for the opt-in real scenarios, which set `FLARE_DEVICE_REAL=1`. The Xcode pick, the
    /// Android SDK search and `booted.json` are read on a worker; each host is made by the first device panel that
    /// needs it. Their events wake the window through one coalesced `UiMsg::Device(Wake)`; the emu host's frame
    /// records go straight to the frame thread (rule 1364).
    #[cfg(any(target_os = "macos", windows))]
    pub fn install_device(&mut self, profile: &std::path::Path) {
        use std::sync::Arc;

        use flare_device::emu::Places;
        use flare_device::emu_client::{EmuConfig, EmuSource};

        use crate::device_ctl::{
            AndroidSdk, Booted, SourceSetup, Started, Starter, XcodeAnswer, booted_file,
        };

        let ios = crate::device_ctl::real_platform();
        let android = crate::device_ctl::android_platform();
        if !ios && !android {
            return;
        }
        if self.deps.e2e && std::env::var_os("FLARE_DEVICE_REAL").is_none() {
            return;
        }
        let dir = std::env::current_exe() // sync-ok: startup, before the window shows
            .ok()
            .and_then(|e| e.parent().map(std::path::Path::to_path_buf))
            .unwrap_or_default();
        // Where `cargo diag -- --device` looks: the default Mac profile logs outside its own folder.
        let logs = crate::startup::logs_dir_of(profile);
        let waker = self.device.waker();
        let frames = self.device.frames();
        frames.borrow_mut().region().set_wake(Arc::clone(&waker));
        let emu_exe = dir.join(flare_win::names::EMU_HOST_EXE);
        #[cfg(target_os = "macos")]
        let sim_exe = dir.join(flare_win::names::SIM_HOST_EXE);
        let starter: Starter = Box::new(move |setup| match setup {
            #[cfg(target_os = "macos")]
            SourceSetup::Xcode(x) => {
                use flare_device::client::{SimConfig, SimSource};
                let mut cfg = SimConfig::new(
                    sim_exe.clone(),
                    x.developer_dir(),
                    logs.join("sim-host.log"),
                );
                cfg.on_event = Some(Arc::clone(&waker));
                let sim = SimSource::start(cfg);
                let ring: Arc<dyn crate::device_frames::RingSource> = Arc::new(sim.frames());
                Some(Started {
                    source: Box::new(sim),
                    ring: Some(ring),
                })
            }
            #[cfg(not(target_os = "macos"))]
            SourceSetup::Xcode(_) => None,
            SourceSetup::Android => {
                let mut cfg = EmuConfig::new(
                    emu_exe.clone(),
                    logs.join("emu-host.log"),
                    Places::from_env(),
                );
                cfg.logs_dir = Some(logs.clone());
                cfg.on_event = Some(Arc::clone(&waker));
                cfg.on_region = Some(frames.borrow_mut().region().sink());
                Some(Started {
                    source: Box::new(EmuSource::start(cfg)),
                    #[cfg(target_os = "macos")]
                    ring: None,
                })
            }
        });
        let booted = booted_file(profile);
        self.device.install_real(
            starter,
            Some(booted.clone()),
            std::rc::Rc::new(|_dev_dir, _udids| {
                #[cfg(target_os = "macos")]
                crate::device_ctl::spawn_detached(crate::device_ctl::shutdown_command(
                    _dev_dir, _udids,
                ));
            }),
        );
        if android {
            let exe = dir.join(flare_win::names::EMU_HOST_EXE);
            self.device.install_android(std::rc::Rc::new(move |avds| {
                crate::device_ctl::spawn_detached(crate::device_ctl::emu_shutdown_command(
                    &exe, avds,
                ));
            }));
        }
        self.panels.set_device_offered(true);
        let post = Arc::clone(&self.deps.post);
        std::thread::spawn(move || {
            #[cfg(target_os = "macos")]
            let xcode = if ios {
                flare_device::xcode::find()
            } else {
                None
            };
            #[cfg(not(target_os = "macos"))]
            let xcode = None;
            let answer = XcodeAnswer {
                xcode,
                android: android.then(|| AndroidSdk::find(&Places::from_env())),
                booted: Booted::load(&booted),
            };
            post(UiMsg::Device(DeviceMsg::Xcode(answer)));
        });
    }

    /// Quit (rule 1319): the sim host goes, and the simulators Flare booted are shut down, detached, when the setting
    /// is on. Quit never waits for them.
    pub(super) fn device_quit(&mut self) {
        let on = flare_settings::agent_prefs::device_shutdown_on_quit(&self.prefs);
        self.device.quit(on);
    }

    fn device_after_input(&mut self) {
        let Some(app) = self.app() else { return };
        self.device.push(&app);
    }

    pub(super) fn device_pointer(&mut self, kind: i32, x: f32, y: f32, button: i32, mods: i32) {
        let Some(app) = self.app() else { return };
        if kind == 0 {
            self.panel_focus_seen = true;
        }
        self.device.page_pointer(&app, kind, x, y, button, mods);
        self.device_after_input();
    }

    pub(super) fn device_wheel(&mut self, x: f32, y: f32, dx: f32, dy: f32) {
        let Some(app) = self.app() else { return };
        self.device.page_wheel(&app, x, y, dx, dy);
        self.device_after_input();
    }

    pub(super) fn device_key(&mut self, down: bool, text: &str, mods: i32, repeat: bool) {
        self.device.page_key(down, text, mods, repeat);
        self.device_after_input();
    }

    pub(super) fn device_act(&mut self, name: &str) {
        let effects = self.device.act(name);
        self.apply_device(effects);
        self.refresh();
    }

    pub(super) fn device_setup(&mut self) {
        let effects = self.device.setup_clicked();
        self.apply_device(effects);
        self.refresh();
    }

    /// The licence screen's [Cancel] (Android setup).
    pub(super) fn device_cancel(&mut self) {
        let effects = self.device.cancel_clicked();
        self.apply_device(effects);
        self.refresh();
    }

    pub(super) fn device_pick(&mut self, i: i32) {
        let effects = self.device.pick(i);
        self.apply_device(effects);
        self.refresh();
    }

    /// The person took over the front device panel (the e2e's stand-in for their press, `DeviceUserInput`).
    pub fn device_user_input(&mut self) {
        if let Some(tab) = self.device.shown().map(str::to_string) {
            self.device.person_input(&tab);
            // As the person's real input does: what the takeover hid is drawn now, not at some later tick.
            self.device_after_input();
        }
    }

    /// The window is occluded (macOS): the device's stream pauses, the web page rests (rule 1816) and the agent
    /// marks stand (no frame of a covered window is seen, and each one redrew the whole window). Not under
    /// `--e2e`, where the parked window may count as hidden (rule 1117) and the scenario still reads the frames handed
    /// to Slint.
    pub fn on_occluded(&mut self, hidden: bool) {
        let hidden = hidden && !self.deps.e2e;
        self.device.set_occluded(hidden);
        self.web.set_occluded(hidden);
        self.set_marks_occluded(hidden);
        self.refresh();
    }

    /// The `device.state` probe.
    pub fn device_probe(&self) -> serde_json::Value {
        self.device.probe()
    }

    /// The device controller (tests).
    #[cfg(test)]
    pub(crate) fn device_mut(&mut self) -> &mut crate::device_ctl::DeviceCtl {
        &mut self.device
    }
}
