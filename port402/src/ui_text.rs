//! The GUI and the isolated test runner must use the same presentation rules.

// Passive observations can append to the history during these four seconds.
// Keep the action's own text, including its timestamp, even if the bounded
// journal rotates an entry or a new conflict is detected.
pub(crate) struct ActionNotice {
    pub text: String,
    until: std::time::Instant,
}
impl ActionNotice {
    pub fn new(text: String, now: std::time::Instant) -> Self {
        Self {
            text,
            until: now + std::time::Duration::from_secs(4),
        }
    }

    pub fn expired(&self, now: std::time::Instant) -> bool {
        now >= self.until
    }
}

pub(crate) fn activity_line<'a>(
    notice: Option<&'a ActionNotice>,
    history: &'a [String],
) -> Option<&'a String> {
    notice.map(|n| &n.text).or_else(|| history.last())
}

#[cfg(test)]
#[test]
fn passive_status_cannot_replace_the_current_action_notice() {
    use std::time::{Duration, Instant};
    let now = Instant::now();
    let mut history = vec![String::from("13:02:28  Восстановление отложено")];
    let notice = ActionNotice::new(history[0].clone(), now);
    history.push(String::from("13:02:28  Возможный конфликт"));
    assert_eq!(activity_line(Some(&notice), &history), history.first());
    assert!(!notice.expired(now + Duration::from_millis(3999)));
    assert!(notice.expired(now + Duration::from_secs(4)));
    assert_eq!(activity_line(None, &history), history.last());
    history.remove(0);
    assert_eq!(notice.text, "13:02:28  Восстановление отложено");
    assert_eq!(activity_line(Some(&notice), &history), Some(&notice.text));
    history.clear();
    assert!(activity_line(None, &history).is_none());
}

pub(crate) fn release_caption(date: &str, bundled: bool) -> String {
    if date.len() == 10
        && date.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 4 | 7) {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
    {
        return format!("  ·  {}.{}.{}", &date[8..], &date[5..7], &date[..4]);
    }
    if bundled {
        "  ·  В комплекте".into()
    } else {
        String::new()
    }
}
#[cfg(test)]
#[test]
fn release_dates_are_local_and_invalid_input_does_not_break_the_list() {
    assert_eq!(release_caption("2026-09-20", true), "  ·  20.09.2026");
    assert_eq!(release_caption("2026--0-15", false), "");
    assert_eq!(release_caption("неизв", false), "");
    assert_eq!(release_caption("", true), "  ·  В комплекте");
}

pub(crate) fn dns_system_matches(search: &str) -> bool {
    "системный (dhcp) автоматически dns от роутера или провайдера".contains(search)
}
#[cfg(test)]
#[test]
fn dns_system_option_is_searchable_and_does_not_replace_a_filtered_result() {
    for s in ["", "dhcp", "системный", "авто", "роутер"] {
        assert!(dns_system_matches(s));
    }
    for s in ["cloudflare", "192.0.2.111", "приватность", "doh"] {
        assert!(!dns_system_matches(s));
    }
}

pub(crate) fn rich_hint(key: &str) -> Option<(&'static str, &'static str)> {
    Some(match key {
        "adv-game-0" => ("Выключен", "Игры и звонки работают как обычно, без обхода."),
        "adv-game-1" => (
            "Только TCP",
            "Пробуйте, если игра не входит в аккаунт или не грузит меню.",
        ),
        "adv-game-2" => (
            "Только UDP",
            "Пробуйте, если нет голоса в Discord или не пускает на игровой сервер.",
        ),
        "adv-game-3" => (
            "TCP и UDP",
            "Самый полный вариант. Начните с него, если не знаете, что выбрать.",
        ),
        "adv-steam-0" => (
            "Без дополнительных правил",
            "Steam использует текущую стратегию Zapret. Оставьте этот режим, если всё загружается и сохранения синхронизируются.",
        ),
        "adv-steam-1" => (
            "Сообщество и изображения Steam",
            "Включите, если не открывается сообщество, пропали обложки или не отправляются скриншоты в чат. Для серверов изображений Steam режим имеет приоритет над исключениями доменов. Синхронизация не меняется.",
        ),
        "adv-steam-2" => (
            "Сохранения Steam Cloud",
            "Попробуйте, если Steam зависает при синхронизации. Режим настраивает подключение к Amazon в Дублине и пропускает трафик шведского хранилища Azure без обработки Zapret. После перезапуска Zapret повторите синхронизацию в Steam.",
        ),
        "adv-steam-3" => (
            "Медиа и облако",
            "Включает оба правила Steam. Помогает с загрузкой сообщества, обложками, отправкой скриншотов и синхронизацией сохранений. Игровые серверы и голосовой чат настраиваются отдельно.",
        ),
        "adv-ip-0" => (
            "Нет",
            "Обход работает только для сайтов из списков доменов.",
        ),
        "adv-ip-1" => (
            "По списку",
            "Вдобавок обход включается для адресов из списка ниже.",
        ),
        "adv-ip-2" => (
            "Все IP",
            "Обход для любых адресов. Это крайний вариант. Часть сайтов и игр может перестать работать.",
        ),
        "update-ip-list" => (
            "Обновить список адресов",
            "Скачает с GitHub свежие адреса Discord, YouTube и Cloudflare.",
        ),
        "adv-hosts" => (
            "Обновить hosts",
            "После подтверждения добавит в системный файл hosts готовые адреса сервисов и сбросит кеш DNS. Помогает, если провайдер подменяет адреса.",
        ),
        "adv-ws-0" => (
            "Выключен",
            "Обычный режим видео без WS. Попробуйте его, если 1080p или 4K часто останавливается для загрузки.",
        ),
        "adv-ws-4" => (
            "4K",
            "Попробуйте при паузах и долгой перемотке. Вариант Fake с настройками окна TCP от Windows. Качество выбирайте в плеере.",
        ),
        "adv-ws-1" => (
            "ws-fake",
            "Другой способ того же режима. Пробуйте, если с Disorder видео не грузится.",
        ),
        "adv-ws-2" => (
            "ws-disorder",
            "Стоит по умолчанию в самом Zapret. Начните с него.",
        ),
        "adv-ws-3" => (
            "ws-disorder2",
            "Пробуйте, если с Disorder плеер зависает, падает качество или не грузятся превью.",
        ),
        "dns-adapter" => (
            "Сетевой адаптер",
            "Нажмите, чтобы выбрать следующее активное подключение. Перед изменением DNS приложение попросит подтверждение.",
        ),
        "dns-read" => (
            "DNS адаптера",
            "Заново прочитать текущие настройки IPv4 и IPv6 из Windows.",
        ),
        "dns-check" => (
            "Проверка DNS",
            "Проверка измеряет задержку и доступность сервисов. Настройки Windows останутся прежними.",
        ),
        "dns-auto" => (
            "Системный DNS",
            "После подтверждения этот адаптер будет получать адреса DNS для IPv4 и IPv6 автоматически.",
        ),
        "update-batch" => (
            "Обновить компоненты",
            "Выберите компоненты и укажите, нужно ли сохранить личные списки.",
        ),
        _ => return None,
    })
}
#[test]
#[cfg(test)]
fn all_wpf_advanced_modes_and_update_buttons_explain_their_effect() {
    for (prefix, n) in [
        ("adv-ws-", 5),
        ("adv-game-", 4),
        ("adv-steam-", 4),
        ("adv-ip-", 3),
    ] {
        for i in 0..n {
            let (title, details) = rich_hint(&format!("{prefix}{i}")).unwrap();
            assert!(!title.is_empty() && !details.is_empty());
        }
    }
    assert!(
        rich_hint("adv-ip-2")
            .unwrap()
            .1
            .contains("перестать работать")
    );
    assert!(rich_hint("adv-hosts").unwrap().1.contains("подтверждения"));
    assert!(rich_hint("update-ip-list").unwrap().1.contains("GitHub"));
}

const MAP_NOTICE_X: f32 = 39.;
pub(crate) const NOTICE_WIDTH: f32 = 282.;

// Keep notices stationary when map details fade in under the pointer.
pub(crate) fn conflict_origin() -> (f32, f32) {
    (MAP_NOTICE_X, 76.)
}

/// Leave room for both the notice and the clock. The hit target below
/// the heading must move along with the name of the selected VPN.
pub(crate) fn map_caption(meter_x: f32, notice: bool) -> (f32, f32) {
    let x = if notice {
        MAP_NOTICE_X + NOTICE_WIDTH + 20.
    } else {
        41.
    };
    (x, (meter_x - x - 21.).min(440.))
}

pub(crate) type MeterJob = std::sync::Arc<std::sync::atomic::AtomicBool>;

#[derive(Default)]
pub(crate) struct MeterState {
    job: Option<MeterJob>,
    pub guard_checked: bool,
    pub reading: crate::diagnostics::SpeedReading,
    active: bool,
    pending: bool,
    paused: bool,
    economy: bool,
    automatic: bool,
    last_start: Option<std::time::Instant>,
}

impl MeterState {
    /// Detect a real activation edge. Merely redrawing the map, opening a
    /// drawer or crossing the five-minute boundary never starts a transfer.
    pub fn foreground(&mut self, active: bool, now: std::time::Instant) {
        if active
            && !self.active
            && !self.paused
            && !self.economy
            && self.last_start.is_none_or(|t| {
                now.saturating_duration_since(t) >= std::time::Duration::from_secs(300)
            })
        {
            self.pending = true;
        }
        self.active = active;
    }

    /// Connection attempts, recovery and unexpected disconnections may not
    /// fall through to a direct test, even on a later focus notification.
    pub fn route(&mut self, confirmed: bool) {
        self.invalidate();
        self.paused = !confirmed;
        self.pending = confirmed && !self.economy;
        self.last_start = None;
    }

    pub fn economy(&mut self, on: bool) {
        if self.economy == on {
            return;
        }
        self.economy = on;
        if on {
            self.pending = false;
            self.cancel_background();
        } else if !self.paused && self.last_start.is_none() {
            self.pending = true;
        }
    }

    pub fn due(&self) -> bool {
        self.pending && !self.paused && self.active && !self.economy && !self.busy()
    }

    pub fn background(&self) -> bool {
        self.automatic && self.busy()
    }

    pub fn cancel_background(&mut self) {
        if self.background() {
            self.invalidate();
            self.last_start = None;
        }
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    pub fn begin(&mut self, automatic: bool, now: std::time::Instant) -> Option<MeterJob> {
        if self.busy() || automatic && !self.due() {
            return None;
        }
        let job = MeterJob::default();
        self.reading = Default::default();
        self.pending = false;
        self.automatic = automatic;
        self.last_start = Some(now);
        self.job = Some(job.clone());
        Some(job)
    }

    pub fn accept(
        &mut self,
        job: &MeterJob,
        reading: crate::diagnostics::SpeedReading,
        done: bool,
    ) -> bool {
        if !self
            .job
            .as_ref()
            .is_some_and(|j| std::sync::Arc::ptr_eq(j, job))
        {
            return false;
        }
        if job.load(std::sync::atomic::Ordering::Acquire) {
            self.invalidate();
            return false;
        }
        self.reading = reading;
        if done {
            self.job = None;
        }
        true
    }

    pub fn invalidate(&mut self) {
        if let Some(job) = self.job.take() {
            job.store(true, std::sync::atomic::Ordering::Release);
        }
        self.reading = Default::default();
    }

    pub fn rates(&self) -> (String, String) {
        let display = |v: Option<f64>| {
            if self.busy() && v.is_none() {
                "…".into()
            } else {
                meter_number(v)
            }
        };
        let down = if self.reading.download_done {
            meter_number(self.reading.download)
        } else {
            display(self.reading.download)
        };
        let mut up = display(self.reading.upload);
        if self.reading.short_upload && self.reading.upload.is_some() {
            up.insert(0, '≈');
        }
        (down, up)
    }
}

impl Drop for MeterState {
    fn drop(&mut self) {
        self.invalidate();
    }
}

#[cfg(test)]
#[test]
fn meter_only_uses_real_activation_edges_and_measures_once_per_route() {
    let now = std::time::Instant::now();
    let seconds = |n| now + std::time::Duration::from_secs(n);
    let mut m = MeterState::default();
    assert!(m.begin(true, now).is_none());
    m.foreground(true, now);
    assert!(m.due());
    let first = m.begin(true, now).unwrap();
    assert!(m.background() && !m.due());
    assert!(m.begin(true, now).is_none() && m.begin(false, now).is_none());
    assert!(m.accept(&first, Default::default(), true));
    m.foreground(false, seconds(1));
    m.foreground(true, seconds(299));
    assert!(!m.due());
    m.foreground(true, seconds(300));
    assert!(!m.due()); // no periodic timer
    m.foreground(false, seconds(300));
    m.foreground(true, seconds(300));
    assert!(m.due());
    let click = m.begin(false, seconds(300)).unwrap();
    assert!(m.accept(&click, Default::default(), true));
    m.foreground(false, seconds(301));
    m.foreground(true, seconds(599));
    assert!(!m.due());
    m.route(true);
    let vpn = m.begin(true, seconds(599)).unwrap();
    m.route(false);
    assert!(vpn.load(std::sync::atomic::Ordering::Acquire));
    m.foreground(false, seconds(600));
    m.foreground(true, seconds(950));
    assert!(m.begin(true, seconds(950)).is_none());
    m.route(true);
    let resumed = m.begin(true, seconds(951)).unwrap();
    assert!(!m.accept(&vpn, Default::default(), true));
    assert!(m.accept(&resumed, Default::default(), true));
    assert!(!m.due());
    m.route(true);
    let in_flight = m.begin(true, seconds(960)).unwrap();
    in_flight.store(true, std::sync::atomic::Ordering::Release);
    assert!(!m.accept(&in_flight, Default::default(), true));
    assert!(!m.busy() && !m.due());
}

#[cfg(test)]
#[test]
fn meter_economy_is_manual_even_after_reconnect_and_background_waits_for_show() {
    let now = std::time::Instant::now();
    let mut m = MeterState::default();
    m.route(true);
    m.foreground(false, now);
    assert!(!m.due());
    m.foreground(true, now);
    let auto = m.begin(true, now).unwrap();
    m.economy(true);
    assert!(auto.load(std::sync::atomic::Ordering::Acquire));
    assert!(!m.background() && !m.busy());
    m.route(true);
    m.foreground(false, now);
    m.foreground(true, now + std::time::Duration::from_secs(360));
    assert!(m.begin(true, now).is_none());
    let manual = m.begin(false, now).unwrap();
    m.cancel_background();
    assert!(m.busy() && !m.background());
    assert!(m.accept(&manual, Default::default(), true));
    m.economy(false);
    assert!(!m.due()); // just measured manually
    m.route(false);
    m.economy(true);
    m.economy(false);
    assert!(!m.due());
    m.route(true);
    let fresh = m.begin(true, now).unwrap();
    m.cancel_background();
    assert!(fresh.load(std::sync::atomic::Ordering::Acquire));
    assert!(!m.busy() && !m.due());
}

#[cfg(test)]
#[test]
fn meter_rejects_late_answers_without_clearing_a_new_measurement() {
    let mut meter = MeterState::default();
    assert_eq!(meter.rates(), ("—".into(), "—".into()));
    let old = meter.begin(false, std::time::Instant::now()).unwrap();
    assert!(meter.begin(false, std::time::Instant::now()).is_none());
    assert_eq!(meter.rates(), ("…".into(), "…".into()));
    let partial = crate::diagnostics::SpeedReading {
        download: Some(151.3),
        upload: None,
        latency: Some(41),
        ..Default::default()
    };
    assert!(meter.accept(&old, partial, false));
    assert_eq!(meter.rates(), ("151,3".into(), "…".into()));
    meter.invalidate();
    assert!(old.load(std::sync::atomic::Ordering::Acquire));
    let current = meter.begin(false, std::time::Instant::now()).unwrap();
    assert!(!meter.accept(&old, partial, true));
    assert!(meter.busy() && meter.reading.latency.is_none());
    assert!(meter.accept(&current, partial, true));
    assert_eq!(meter.rates(), ("151,3".into(), "—".into()));
    assert!(!meter.busy());
    assert!(!meter.accept(&current, partial, false));
    let last = meter.begin(false, std::time::Instant::now()).unwrap();
    drop(meter);
    assert!(last.load(std::sync::atomic::Ordering::Acquire));
}

/// Both rows share one physical grid. Values, missing data and the progress
/// ellipsis must never move the refresh target, divider or VPN caption.
pub(crate) struct MapMeter {
    pub plate: crate::glass_motion::Face,
    pub clock: crate::glass_motion::Face,
    pub rates: crate::glass_motion::Face,
    pub divider: f32,
    pub refresh: crate::glass_motion::Face,
    pub refresh_hit: crate::glass_motion::Face,
}
impl MapMeter {
    pub fn new(width: f32) -> Self {
        use crate::glass_motion::Face;
        let x = width - 40. - 252.;
        let y = 76.;
        Self {
            plate: Face::new(x, y, 252., 54.),
            clock: Face::new(x + 5., y + 5., 78., 44.),
            divider: x + 88.,
            rates: Face::new(x + 92., y + 5., 112., 44.),
            refresh: Face::new(x + 210., y + 11., 32., 32.),
            refresh_hit: Face::new(x + 206., y + 7., 40., 40.),
        }
    }
}

pub(crate) fn meter_number(value: Option<f64>) -> String {
    match value {
        Some(n) if n.is_finite() && n > 0. => {
            if n < 0.1 {
                "<0,1".into()
            } else if n >= 99_999.5 {
                ">99999".into()
            } else if n >= 999.95 {
                format!("{n:.0}")
            } else {
                format!("{n:.1}").replace('.', ",")
            }
        }
        _ => "—".into(),
    }
}

pub(crate) fn meter_clock(seconds: u64) -> String {
    let hours = seconds / 3600;
    if hours <= 9999 {
        format!("{hours:02}:{:02}:{:02}", seconds / 60 % 60, seconds % 60)
    } else {
        format!("{} д {:02} ч", hours / 24, hours % 24)
    }
}

#[cfg(test)]
#[test]
fn vpn_heading_and_hit_target_fit_between_notice_and_speed_meter() {
    for width in [880., 952., 1200., 1440., 1920.] {
        let grid = MapMeter::new(width);
        let meter = grid.plate.x;
        let (x, span) = map_caption(meter, true);
        assert!(x - 4. >= conflict_origin().0 + NOTICE_WIDTH + 16.);
        assert!(span >= 210. && x + span + 20. <= meter);
        assert_eq!(map_caption(meter, false), (41., 440.));
        assert_eq!(meter + grid.plate.w, width - 40.);
        assert_eq!(grid.clock.y, grid.rates.y);
        assert_eq!(grid.clock.h, grid.rates.h);
        assert!(grid.clock.x + grid.clock.w < grid.divider && grid.divider < grid.rates.x);
        assert!(grid.rates.x + grid.rates.w < grid.refresh_hit.x);
        assert_eq!(grid.refresh.icon(16.), grid.refresh_hit.icon(16.));
        let b = grid.refresh;
        assert_eq!(b.w, b.h);
        assert_eq!(grid.plate.y + grid.plate.h / 2., b.y + b.h / 2.);
        assert_eq!(width - 40. - b.x - b.w, 10.);
    }
}

#[cfg(test)]
#[test]
fn meter_keeps_short_unambiguous_values_on_both_rows() {
    for (n, text) in [
        (None, "—"),
        (Some(0.), "—"),
        (Some(f64::NAN), "—"),
        (Some(f64::INFINITY), "—"),
        (Some(0.002), "<0,1"),
        (Some(0.1), "0,1"),
        (Some(99.9), "99,9"),
        (Some(100.), "100,0"),
        (Some(999.99), "1000"),
        (Some(10_000.), "10000"),
        (Some(110_000.), ">99999"),
    ] {
        assert_eq!(meter_number(n), text);
    }
    assert_eq!(meter_clock(0), "00:00:00");
    assert_eq!(meter_clock(100 * 3600 - 1), "99:59:59");
    assert_eq!(meter_clock(100 * 3600), "100:00:00");
    assert_eq!(meter_clock(10_000 * 3600), "416 д 16 ч");
}

#[derive(Default)]
pub(crate) struct ServiceHealth {
    pub zapret_failed: bool,
    pub telegram_failed: bool,
    pub zapret_launch_pending: bool,
}

impl ServiceHealth {
    pub fn finish_zapret(&mut self, running: bool, failed: bool, unexpected: bool) {
        let launched = std::mem::take(&mut self.zapret_launch_pending);
        if unexpected || (launched && failed) {
            self.zapret_failed = true;
        } else if running && !failed {
            self.zapret_failed = false;
        }
    }
}

#[derive(Default)]
pub(crate) struct HomeServices {
    pub vpn: bool,
    pub guarded: bool,
    pub zapret: bool,
    pub telegram: bool,
    pub outside_z: bool,
    pub outside_tg: bool,
    pub error: bool,
    pub available: bool,
}

pub(crate) struct ServicesText {
    pub title: &'static str,
    pub note: String,
    pub tooltip: String,
    pub foreign: bool,
}

impl HomeServices {
    pub fn text(&self) -> ServicesText {
        let own = [
            (
                self.vpn,
                if self.guarded {
                    "VPN (Kill Switch)"
                } else {
                    "VPN"
                },
            ),
            (self.zapret, "Zapret"),
            (self.telegram, "TgWsProxy"),
        ]
        .into_iter()
        .filter_map(|(on, label)| on.then_some(label))
        .collect::<Vec<_>>();
        let outside = [
            (self.outside_z && !self.zapret, "Zapret"),
            (self.outside_tg && !self.telegram, "TgWsProxy"),
        ]
        .into_iter()
        .filter_map(|(on, label)| on.then_some(label))
        .collect::<Vec<_>>()
        .join(" · ");
        let foreign = !outside.is_empty();
        let names = own.join(" · ");
        let all = "Zapret · TgWsProxy · VPN";
        let tooltip = if foreign {
            if own.is_empty() {
                format!("Запущено в другом приложении — {outside}")
            } else {
                format!("Здесь работает {names}\nВ другом приложении — {outside}")
            }
        } else if names.is_empty() {
            all.into()
        } else {
            names.clone()
        };
        let (title, note) = if self.error {
            ("Ошибка", "подробнее в логе".into())
        } else if self.available {
            ("Обновление", "есть новые версии".into())
        } else if own.is_empty() && foreign {
            ("Другая копия", outside)
        } else if own.is_empty() {
            ("Выключены", all.into())
        } else if own.len() == 1 {
            ("Работает", names)
        } else {
            ("Работают", names)
        };
        ServicesText {
            title,
            note,
            tooltip,
            foreign,
        }
    }
}

#[cfg(test)]
#[test]
fn conflict_notice_stays_in_the_map_margin() {
    let (x, y) = conflict_origin();
    assert_eq!((x, y), (39., 76.));
    assert!(x + NOTICE_WIDTH + 20. <= map_caption(540., true).0);
}

#[cfg(test)]
#[test]
fn home_services_separate_foreign_processes_and_prioritize_errors() {
    let mut s = HomeServices::default();
    assert_eq!(s.text().note, "Zapret · TgWsProxy · VPN");
    s.outside_z = true;
    s.outside_tg = true;
    assert_eq!(s.text().title, "Другая копия");
    assert_eq!(s.text().note, "Zapret · TgWsProxy");
    s.vpn = true;
    s.guarded = true;
    assert_eq!(s.text().title, "Работает");
    assert_eq!(s.text().note, "VPN (Kill Switch)");
    assert!(
        s.text().foreign
            && s.text()
                .tooltip
                .contains("В другом приложении — Zapret · TgWsProxy")
    );
    s.zapret = true;
    s.telegram = true;
    assert_eq!(s.text().title, "Работают");
    assert!(!s.text().foreign);
    s.available = true;
    assert_eq!(s.text().title, "Обновление");
    s.error = true;
    assert_eq!(s.text().title, "Ошибка");
    assert_eq!(s.text().tooltip, "VPN (Kill Switch) · Zapret · TgWsProxy");
}

#[cfg(test)]
#[test]
fn cancelled_probes_are_not_service_failures() {
    let mut service = ServiceHealth::default();
    service.finish_zapret(false, true, false);
    assert!(!service.zapret_failed);
    service.zapret_launch_pending = true;
    service.finish_zapret(false, true, false);
    assert!(service.zapret_failed && !service.zapret_launch_pending);
    service.finish_zapret(false, false, false);
    assert!(service.zapret_failed);
    service.finish_zapret(true, false, false);
    assert!(!service.zapret_failed);
    service.finish_zapret(false, true, true);
    assert!(service.zapret_failed);
}

// WPF's editor uses a 12.5 initial size and a one-point increment.
// Keep reading the existing integer percentage from Rust profiles.
pub(crate) fn editor_scale(percent: u64, delta: i32) -> u64 {
    let n = percent.clamp(48, 320) as i32;
    (n + 8 * delta.signum()).clamp(48, 320) as u64
}
pub(crate) fn map_point(x: f64, y: f64) -> (f64, f64) {
    let tenth = |v: f64| (v * 10.).round_ties_even() / 10.;
    let lat = tenth((89. - (y - 10.) / 2.).clamp(-90., 90.));
    let lon = tenth(((x - 14.) / 2.15 - 179.).clamp(-180., 180.));
    (
        (14. + (lon + 179.) * 2.15).clamp(0., 800.),
        (10. + (89. - lat) * 2.).clamp(0., 334.),
    )
}
#[test]
fn editor_matches_wpf_size_steps_and_map_clamps_to_the_world() {
    assert_eq!((editor_scale(100, 1), editor_scale(100, -1)), (108, 92));
    assert_eq!(editor_scale(48, -1) as f32 / 8., 6.);
    assert_eq!(editor_scale(320, 1) as f32 / 8., 40.);
    assert_eq!(editor_scale(u64::MAX, 0), 320);
    let (a, b) = map_point(0., 0.);
    assert!((a - 11.85).abs() < 0.001 && (b - 8.).abs() < 0.001);
    let (x, y) = map_point(800., 334.);
    assert!((x - 785.85).abs() < 0.001 && y == 334.);
}

/// The map stores the actual click. Only the displayed marker needs a
/// bottom margin so neither the ring nor its centre is clipped.
pub(crate) fn pin_y(y: f64) -> f32 {
    y.clamp(0., 326.) as f32
}

#[derive(Default)]
pub(crate) struct MapHover {
    pub shown: bool,
    left: Option<std::time::Instant>,
}
impl MapHover {
    pub fn hover(&mut self, inside: bool, now: std::time::Instant) -> bool {
        let before = self.shown;
        if inside {
            self.left = None;
            self.shown = true;
        } else if self.shown {
            self.left.get_or_insert(now);
        }
        before != self.shown
    }
    pub fn poll(&mut self, now: std::time::Instant) -> bool {
        if self.left.is_some_and(|t| {
            now.saturating_duration_since(t) >= std::time::Duration::from_millis(450)
        }) {
            *self = Self::default();
            return true;
        }
        false
    }
}

#[test]
fn map_info_leaves_after_450_ms_and_returns_without_a_flash() {
    let mut m = MapHover::default();
    let t = std::time::Instant::now();
    let ms = |n| t + std::time::Duration::from_millis(n);
    assert!(m.hover(true, t));
    assert!(!m.hover(false, t));
    assert!(!m.poll(ms(449)));
    assert!(!m.hover(true, ms(449)));
    assert!(!m.poll(ms(700)));
    assert!(m.shown);
    m.hover(false, ms(720));
    m.hover(false, ms(990));
    assert!(m.poll(ms(1170)));
    assert!(!m.shown);
    assert_eq!(pin_y(map_point(800., 334.).1), 326.);
    assert_eq!(pin_y(76.5), 76.5);
}

// GPUI places the whole tooltip 1 DIP below the pointer, or flips it above.
// Keep a 6 DIP visual gap from the control on either side. Use the same
// outer height along the row so sliding the mouse cannot change the side.
// For large map surfaces limit the gap to the local area under the pointer.
pub(crate) fn hint_insets(top: f32, bottom: f32, pointer: f32) -> (f32, f32) {
    let at = pointer.clamp(top, bottom.max(top));
    (
        (bottom - at).clamp(0., 72.) + 5.,
        (at - top).clamp(0., 72.) + 5.,
    )
}

#[test]
fn hints_clear_each_edge_of_a_scrolled_button() {
    for top in [-6.25, 0., 81.75, 469., 615.5] {
        for height in [16., 22., 28., 32., 40., 52., 72.] {
            for fraction in [0., 0.1, 0.5, 0.91, 1.] {
                let bottom = top + height;
                let at = top + fraction * height;
                let (above_text, below_text) = hint_insets(top, bottom, at);
                let below = at + 1. + above_text;
                let above = at - 1. - below_text;
                assert!((below - bottom - 6.).abs() < 0.001);
                assert!((top - above - 6.).abs() < 0.001);
                assert!((above_text + below_text - height - 10.).abs() < 0.001);
            }
        }
    }
    assert_eq!(hint_insets(-100., 500., 200.), (77., 77.));
}
