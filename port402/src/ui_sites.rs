// The small seven-site WPF check is separate from network diagnostics.
#[derive(Default)]
struct SiteDialog {
    cancel: Arc<AtomicBool>,
    rows: [Option<Option<(u16, u64)>>; 7],
}
impl Drop for SiteDialog {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release)
    }
}
impl SiteDialog {
    fn start(cx: &mut Context<AuxUi>) -> Self {
        let state = Self::default();
        for index in 0..crate::servers::http::SITES.len() {
            let cancel = state.cancel.clone();
            cx.spawn(async move |weak, cx| {
                let token = cancel.clone();
                let result = cx
                    .background_executor()
                    .spawn(async move { crate::servers::http::measure_site(index, &token) })
                    .await;
                let _ = weak.update(cx, |v, cx| {
                    if !cancel.load(Ordering::Acquire) && Arc::ptr_eq(&cancel, &v.sites.cancel) {
                        v.sites.rows[index] = Some(result);
                        cx.notify()
                    }
                });
            })
            .detach();
        }
        state
    }
}
impl Board<'_, '_, '_> {
    fn sites_dialog(&mut self, d: &AuxUi) {
        self.strong(22., 15., 174., "Проверка сайтов", 19., FG);
        self.label(
            196.,
            21.,
            265.,
            "что открывается прямо сейчас",
            12.5,
            TEXT,
            false,
        );
        self.aux_close(480., 18.);
        self.line(0., 54., 520.);
        let rows = &d.sites.rows;
        let done = rows.iter().flatten().count();
        let ok = rows.iter().flatten().flatten().count();
        let text = if done < rows.len() {
            format!("Проверяю сайты… Готово {done} из {}", rows.len())
        } else if ok == rows.len() {
            "Ответили все сайты".into()
        } else {
            format!("Ответили {ok} из {} сайтов", rows.len())
        };
        self.label(25., 77., 467., text, 13.4, FG, true);
        self.sub(
            25.,
            100.,
            469.,
            "Проверяем соединение по HTTPS без входа в аккаунт.",
        );
        self.surface(23., 135., 474., 330., 17., CARD, 1., LINE);
        for (i, (label, _)) in crate::servers::http::SITES.iter().enumerate() {
            let y = 146. + i as f32 * 44.;
            let (dot, value) = match rows[i] {
                None => (GRAY, "Проверяю…".into()),
                Some(None) => (0xef6262, "Не открывается".into()),
                Some(Some((code, ms))) if code >= 400 => {
                    (0xeab308, format!("Ответил · HTTP {code} · {ms} мс"))
                }
                Some(Some((_, ms))) => (GREEN, format!("Открывается · {ms} мс")),
            };
            self.surface(39., y + 17., 10., 10., 5., dot, 0., dot);
            self.strong(64., y + 11., 189., *label, 14., FG);
            self.right(240., y + 12., 238., value, 12.5, TEXT, false);
        }
        self.line(0., 487., 520.);
        if done == rows.len() {
            self.solid(217., 510., 159., 34., "Проверить снова", "sites-again")
        } else {
            self.center(
                217.,
                517.,
                159.,
                "Проверяю…".to_owned(),
                12.5,
                TEXT,
                FontWeight::SEMIBOLD,
            )
        }
        self.outline(384., 510., 111., 34., "Закрыть", "close");
    }
}
