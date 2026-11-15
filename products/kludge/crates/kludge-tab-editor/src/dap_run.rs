//! Run a launch entry without the debugger (`r` in the `F5` picker, VS
//! Code's "Run Without Debugging"): `kludge_dap::DapManager::run` spawns
//! the entry's program with no adapter; its output reaches the debug
//! panel's console through the trace, like a debuggee's. `S-F5` / `<leader>
//! d s` stops it, `<leader> d r` runs it again. A run and a debug session
//! are mutually exclusive. Events drain in `Tab::poll` (`drain_run_events`),
//! never in `render`.

use super::*;

/// The run in flight.
pub(crate) struct DapRun {
    pub(crate) name: String,
    pub(crate) handle: kludge_dap::RunHandle,
    pub(crate) events: std_mpsc::Receiver<DapEvent>,
}

impl EditorTab {
    /// Picker `r`: the selected entry, its variables substituted as for a
    /// debug launch, run without the debugger.
    pub(crate) fn dap_run_picked(&mut self) {
        let Some(picker) = self.dap_picker.take() else {
            return;
        };
        let Some(cfg) = picker.configs.get(picker.cursor).cloned() else {
            return;
        };
        if self.dap.is_none() {
            return;
        }
        if let Some(resolved) = self.dap_resolve_launch(&cfg) {
            self.dap_run_resolved(resolved);
        }
    }

    /// Run a resolved launch config without the debugger: refused while a
    /// debug session or another run is live; remembered for `<leader> d
    /// r`; the debug panel opened.
    pub(crate) fn dap_run_resolved(&mut self, launch: LaunchConfig) {
        if !matches!(self.dap_state, DapState::Idle) || self.dap_session.is_some() {
            self.set_status(
                "dap: a debug session is running - S-F5 stops it".into(),
                StatusKind::Info,
            );
            return;
        }
        if let Some(run) = &self.dap_run {
            self.set_status(
                format!("run: {} is still running - S-F5 stops it", run.name),
                StatusKind::Info,
            );
            return;
        }
        let Some(dap) = self.dap.clone() else {
            self.set_status("dap: not configured".into(), StatusKind::Error);
            return;
        };
        let name = launch.name.clone();
        let trace = self.dap_trace();
        if let Some(t) = &trace {
            t.log_note(&format!("--- run {name} ---"));
        }
        match dap.run(launch.clone()) {
            Ok((handle, events)) => {
                self.dap_last_run = Some(launch);
                self.dap_last_was_run = true;
                self.dap_run = Some(DapRun {
                    name: name.clone(),
                    handle,
                    events,
                });
                self.dap_run_title = Some(format!("run: {name}"));
                let msg = if self.dap_open_panel_for_launch() {
                    format!("run: {name} | {DAP_PANEL_ANNOUNCE}")
                } else {
                    format!("run: {name}")
                };
                self.set_status(msg, StatusKind::Info);
            }
            Err(e) => {
                if let Some(t) = &trace {
                    t.log_error(&format!("run {name}: {e}"));
                }
                self.set_status(format!("run: {name}: {e}"), StatusKind::Error);
            }
        }
    }

    /// `S-F5` / `<leader> d s` with a run in flight and no session: kill
    /// it (`Exited` follows). `false` when there is no run to stop.
    pub(crate) fn dap_stop_run(&mut self) -> bool {
        if self.dap_session.is_some() || !matches!(self.dap_state, DapState::Idle) {
            return false;
        }
        let Some(run) = &self.dap_run else {
            return false;
        };
        run.handle.kill();
        let msg = format!("run: stopping {}", run.name);
        self.dap_rerun_pending = false;
        self.set_status(msg, StatusKind::Info);
        true
    }

    /// `<leader> d r` when the last start was a run: kill it and run it
    /// again once it has exited, or at once when it is not running.
    /// `false` when the last start was not a run.
    pub(crate) fn dap_restart_run(&mut self) -> bool {
        if !self.dap_last_was_run {
            return false;
        }
        let Some(launch) = self.dap_last_run.clone() else {
            return false;
        };
        match &self.dap_run {
            Some(run) => {
                run.handle.kill();
                self.dap_rerun_pending = true;
                self.set_status(
                    format!("run: restarting {}...", launch.name),
                    StatusKind::Info,
                );
            }
            None => self.dap_run_resolved(launch),
        }
        true
    }

    /// `poll`: the run's events. Output goes to the status line (the
    /// console has it from the trace); `Exited` / `Terminated` end the
    /// run (and start a pending rerun). Whether anything landed.
    pub(crate) fn drain_run_events(&mut self) -> bool {
        let Some(run) = &self.dap_run else {
            return false;
        };
        let mut events = Vec::new();
        let mut gone = false;
        loop {
            match run.events.try_recv() {
                Ok(ev) => events.push(ev),
                Err(std_mpsc::TryRecvError::Empty) => break,
                Err(std_mpsc::TryRecvError::Disconnected) => {
                    gone = true;
                    break;
                }
            }
        }
        let ended = |e: &DapEvent| matches!(e, DapEvent::Terminated | DapEvent::Exited(_));
        // A task gone without its end is an end too.
        if gone && !events.iter().any(ended) {
            events.push(DapEvent::Terminated);
        }
        let landed = !events.is_empty();
        for ev in events {
            match ev {
                DapEvent::Output { category, text } => self.dap_output_status(&category, &text),
                DapEvent::Exited(code) => {
                    self.dap_run_ended(Some(code));
                    break;
                }
                DapEvent::Terminated => {
                    self.dap_run_ended(None);
                    break;
                }
                _ => {}
            }
        }
        landed
    }

    /// The run ended (`None`: it never started): say how, keep it in the
    /// panel title, and run it again when `<leader> d r` asked.
    fn dap_run_ended(&mut self, code: Option<i64>) {
        let Some(run) = self.dap_run.take() else {
            return;
        };
        let name = run.name;
        let (msg, kind) = match code {
            Some(-1) => (format!("run: {name} killed"), StatusKind::Info),
            Some(c) => (format!("run: {name} exited {c}"), StatusKind::Info),
            None => (format!("run: {name} did not start"), StatusKind::Error),
        };
        self.dap_run_title = Some(msg.clone());
        if std::mem::take(&mut self.dap_rerun_pending)
            && let Some(launch) = self.dap_last_run.clone()
        {
            self.dap_run_resolved(launch);
            return;
        }
        self.set_status(msg, kind);
    }
}
