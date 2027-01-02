// An active candidate owns its process. The previous instance is passed back
// through restore even if the current check fails or the user requests pause.
impl Controller {
    pub fn compare(
        &mut self,
        req: Request,
        cancel: &AtomicBool,
        mut report: impl FnMut(Run),
    ) -> Res<String> {
        if self.state() != req.previous || !req.choice.v2 || !matches!(req.minutes, 0 | 1 | 5 | 15)
        {
            return Err("Исходная стратегия изменилась. Откройте поиск заново".into());
        }
        if !crate::tunnel::admin() {
            return Err("Нужны права администратора".into());
        }
        available(self.pid())?;
        let base = verify(true)?;
        let mut run = Run::create(&req, context(&req.choice)?)?;
        if cancel.load(Ordering::Acquire) {
            return Err("Поиск отменён".into());
        }
        let period = run.remaining();
        let active = Instant::now();
        let previous_ms = run.elapsed;
        let clock = || previous_ms + active.elapsed().as_millis() as u64;
        let started = self.pid();
        let mut restore = None;
        let outcome = std::thread::scope(|scope| -> Res<()> {
            let (end, deadline) = std::sync::mpsc::channel::<()>();
            if let Some(duration) = period {
                std::thread::Builder::new()
                    .spawn_scoped(scope, move || {
                        if matches!(
                            deadline.recv_timeout(duration),
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                        ) {
                            cancel.store(true, Ordering::Release)
                        }
                    })
                    .map_err(|_| "Не удалось запустить таймер проверки")?;
            }
            let _end = end;
            let stopped = || cancel.load(Ordering::Acquire);
            if run.prior.is_none() && started.is_some() && !stopped() {
                run.summary = "Проверяем текущую стратегию".into();
                report(run.clone());
                run.prior = read_network(run.steam, cancel);
                if !stopped() && run.prior.is_none() {
                    return Err("Не завершён исходный замер".into());
                }
            }
            if stopped() {
                return Ok(());
            }
            if self.state() != req.previous || started != self.pid() {
                return Err(CHANGED.into());
            }
            available(self.pid())?;
            restore = self.take_current()?.map(|(child, plan)| {
                drop(child);
                plan
            });
            if run.direct.is_none() {
                available(None)?;
                run.summary = "Проверяем прямое соединение".into();
                run.elapsed = clock();
                report(run.clone());
                run.direct = read_network(run.steam, cancel);
            }
            if stopped() {
                return Ok(());
            }
            if run.direct.as_ref().is_none_or(|v| v.checks[0] == 0) {
                return Err("Контрольный сайт не ответил. Проверьте подключение.".into());
            }
            while !stopped() && !run.done() {
                let index = run.scores.len();
                let v = run.queue.get(index).ok_or(CHANGED)?.clone();
                let rendered = v.render()?;
                let mut c = req.choice.clone();
                c.custom = None;
                c.name = rendered.id();
                c.generated = Some(v);
                c.testing = true;
                if context(&c)? != run.profile {
                    return Err(CHANGED.into());
                }
                run.elapsed = clock();
                run.summary = format!(
                    "{} · {}/{} · {}",
                    if run.pending.is_some() {
                        "Повтор"
                    } else {
                        "Проверка"
                    },
                    index + 1,
                    run.queue.len(),
                    rendered.title
                );
                report(run.clone());
                available(None)?;
                let prepared = Prepared::new(&base, &store::root(), c)?;
                prepared.validate()?;
                if stopped() {
                    break;
                }
                available(None)?;
                let mut process = prepared.launch(false)?;
                let attempt = read_network(run.steam, cancel);
                let alive = process.live();
                available(Some(process.id()))?;
                drop(process);
                if stopped() {
                    break;
                }
                if !alive {
                    return Err("Пробная стратегия завершилась до конца проверки".into());
                }
                if context(&req.choice)? != run.profile {
                    return Err(CHANGED.into());
                }
                run.accept(attempt.ok_or("Не удалось выполнить все замеры")?)?;
                run.elapsed = clock();
                report(run.clone());
            }
            Ok(())
        });
        run.elapsed = clock();
        // A paused result must never appear before the old settings are active again.
        let restored = self.restore(restore);
        run.phase = if restored.is_err() {
            Phase::RestoreError
        } else if outcome.is_err() {
            Phase::Failed
        } else if run.done() {
            Phase::Finished
        } else if cancel.load(Ordering::Acquire) && req.pause.load(Ordering::Acquire) {
            Phase::Paused
        } else if cancel.load(Ordering::Acquire) {
            Phase::Stopped
        } else {
            Phase::Finished
        };
        let outcome = restored.and(outcome);
        run.summary = match &outcome {
            Ok(()) => run.summary_text(),
            Err(e) => e.clone(),
        };
        if let Err(e) = save_run(&store::root(), &run) {
            run.summary = format!("{} · {e}", run.summary)
        }
        let message = run.summary.clone();
        report(run);
        outcome.map(|_| message)
    }
}
