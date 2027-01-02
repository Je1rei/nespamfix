use crate::updates::services::{Owners, ProxyOptions, Restart as ServiceRestart};
enum ProxyMessage {
    Set(Option<ProxyOptions>),
    Tray(u32, bool),
    After(u64),
}
/// A slow proxy startup must never suspend tunnel supervision. The home
/// barrier passes through both queues, after their preceding user commands.
fn proxy_worker(owners: Owners, feed: Sender<Event>, conf: Value) -> Sender<ProxyMessage> {
    let (tx, queue) = mpsc::channel();
    std::thread::spawn(move || {
        let attached = owners.proxy.lock().ok().and_then(|mut proxy| proxy.attach_classic(&conf));
        let mut was_running = attached.is_some();
        let _ = feed.send(Event::TelegramAttached(attached));
        loop {
            let cmd = queue.recv_timeout(Duration::from_secs(1));
            let Ok(mut proxy) = owners.proxy.lock() else {
                let _ = feed.send(Event::Telegram(Err(
                    "Не удалось получить состояние TgWsProxy".into(),
                ), None));
                break;
            };
            let result = match cmd {
                Ok(ProxyMessage::Set(options)) => proxy.change(options),
                Ok(ProxyMessage::Tray(pid, restart)) => proxy.tray(pid, restart),
                Ok(ProxyMessage::After(epoch)) => {
                    if feed.send(Event::ScenarioReady(epoch)).is_err() {
                        break;
                    }
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if !was_running || proxy.running().is_some() {
                        continue;
                    }
                    Err("TgWsProxy завершил работу".into())
                }
            };
            let live = proxy.running();
            was_running = live.is_some();
            if feed.send(Event::Telegram(result, live)).is_err() {
                break;
            }
        }
    });
    tx
}
impl Ui {
    fn service_restart(&self, kinds: impl IntoIterator<Item = Package>) -> ServiceRestart {
        ServiceRestart::selected(
            kinds,
            self.extra.active.as_ref(),
            self.extra.active_pid,
            self.tg_pid,
        )
    }
    fn update_owners(&mut self, report: updates::services::Running) {
        if let Some((choice, pid, rules)) = report.zap {
            if choice.is_some() {
                self.scene.health.zapret_failed = false;
            }
            self.extra.active = choice;
            self.extra.active_pid = pid;
            self.extra.rules = rules;
        }
        if let Some(pid) = report.proxy {
            self.tg_pid = pid;
            self.tg_owned = pid.is_some();
            if self.tg_owned {
                self.scene.health.telegram_failed = false;
            }
        }
        self.monitor_tick();
    }
}
