use crate::closing::{Intent as CloseIntent, State as CloseState, Step as CloseStep};

impl Ui {
    fn close_state(&self) -> CloseState {
        let s = &self.scene;
        let f = &s.flow;
        let trial = &s.servers.trial;
        // A running boot service or a deliberately retained guard is not a
        // pending write. Block interruption of *changes* and their rollback.
        CloseState {
            checking_servers: s.servers.busy()
                || trial.cancel.is_some() && trial.comparing && !trial.recovering,
            changing: self.busy
                || self.tg_busy
                || self.extra.working
                || self.extra.scanning
                || self.extra.generation.search.is_some()
                || self.extra.generation.repair.is_some()
                || self.extra.service.migrating
                || self.extra.dns.pending
                || s.hosts_busy
                || s.ip_refresh
                || s.transfer.busy
                || s.backups.busy
                || s.core.changing
                || s.updates.stop.is_some()
                || trial.cancel.is_some()
                || f.start.is_some()
                || f.stopping.is_some()
                || f.external
                || !f.steps.is_empty()
                || f.pending.is_some(),
            reviewing: self.side == Side::Review && !s.review.preview,
            active: self.vpn_active || self.recovering,
            armed: self.guard == Some(true),
        }
    }
    fn cancel_server_on_close(&mut self) {
        let server = &mut self.scene.servers;
        if let Some(token) = &server.stop {
            token.store(true, Ordering::Release);
        }
        if server.trial.comparing && !server.trial.recovering {
            if let Some(token) = &server.trial.cancel {
                token.store(true, Ordering::Release);
                server.note = "Завершаю пробу и возвращаю прежний режим…".into();
            }
        }
        self.log("Дождитесь завершения отмены проверки серверов перед выходом.");
    }
    fn park_main(&mut self, w: &mut Window, source: CloseIntent, cx: &mut Context<Self>) {
        match self.close_state().decide(source) {
            CloseStep::CancelCheck => self.cancel_server_on_close(),
            CloseStep::Park => {
                self.scene.switches.cancel(w);
                self.finish_drag(None, w, cx);
                self.scene.settle_layers(Instant::now(), true, self.side);
                self.scene.animating = false;
                if !self.tray.as_mut().is_some_and(|t| t.hide()) {
                    // There may be no notification area or another foreground
                    // HWND. Keep an accessible taskbar window in that case.
                    w.minimize_window();
                }
            }
            _ => {}
        }
    }
    fn wait_for_changes(&mut self) {
        if self.extra.scanning {
            self.extra.cancel.store(true, Ordering::Release);
        }
        for token in [&self.extra.generation.search, &self.extra.generation.repair]
            .into_iter()
            .flatten()
        {
            token.store(true, Ordering::Release);
        }
        self.log("Идёт операция. Дождитесь её завершения и повторите выход.");
    }
    fn drafts_open(&self, cx: &App) -> bool {
        self.page == Page::Editor && self.editor_dirty()
            || self.dialogs[AuxKind::Telegram as usize].is_some_and(|h| {
                h.read(cx)
                    .is_ok_and(|d| d.tg.dirty() || d.tg.edit_key.is_some())
            })
    }
    fn may_pass_to_new_client(&mut self, cx: &App) -> bool {
        let state = self.close_state();
        if state.changing || state.checking_servers || state.reviewing || state.active {
            self.log("Дождитесь завершения операций и отключите VPN перед перезапуском.");
            return false;
        }
        if self.drafts_open(cx) {
            self.log("Сохраните изменения в редакторе перед перезапуском.");
            return false;
        }
        true
    }
    fn request_quit(&mut self, discard: bool, cx: &mut Context<Self>) {
        if let Some(t) = &self.tray {
            if t.parked() {
                t.reveal()
            }
        }
        cx.activate(true);
        cx.notify();
        let state = self.close_state();
        let step = state.decide(CloseIntent::Quit);
        if step == CloseStep::CancelCheck {
            return self.cancel_server_on_close();
        }
        if step == CloseStep::Wait {
            if state.reviewing {
                self.log("Сначала завершите проверку приложений или нажмите «Отмена».");
            } else {
                self.wait_for_changes()
            }
            return;
        }
        if self.scene.transfer.visible
            || self.scene.mod_dialog.visible
            || self.side == Side::Tool(Tool::Confirm)
        {
            self.log("Перед выходом закройте открытый диалог.");
            return;
        }
        if !discard && self.drafts_open(cx) {
            self.prompt(
                "В редакторе остались несохранённые изменения. Выйти без сохранения?",
                "quit-discard",
            );
            return;
        }
        if self.scene.zoom_changed.take().is_some() {
            self.save()
        }
        if step == CloseStep::Review {
            self.start_review(None);
            if self.side == Side::Review && !self.scene.review.preview {
                self.scene.review.exiting = true;
            }
        } else if step == CloseStep::Quit {
            cx.quit()
        }
    }
    fn finish_review(&mut self, success: bool, keep: bool, cx: &mut Context<Self>) {
        let closing = self.side == Side::Review && self.scene.review.exiting;
        let may_quit = self
            .close_state()
            .reviewed(closing, success, keep, self.guard);
        self.scene.review.loading = false;
        if self.side == Side::Review {
            self.show(Side::Vpn);
        }
        if may_quit {
            cx.quit();
        } else if closing && success {
            self.log("Проверьте состояние VPN и блокировки перед выходом.");
        }
    }
}
