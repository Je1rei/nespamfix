// Hover hints use the same type and spacing as the original NfToolTip style.
struct Hint {
    title: Option<&'static str>,
    message: SharedString,
    light: bool,
    face: &'static str,
    gap: (f32, f32),
    arrival: Option<Instant>,
}
impl Hint {
    fn attach(
        hit: Stateful<Div>,
        title: Option<&'static str>,
        message: SharedString,
        face: &'static str,
        light: bool,
        quiet: bool,
    ) -> Stateful<Div> {
        // This invisible child records the final viewport bounds including
        // scroll and drawer translation. It has no hitbox or painting work.
        let row = std::rc::Rc::new(std::cell::Cell::new(None));
        let geometry = row.clone();
        let marker = canvas(
            move |bounds, _, _| {
                geometry.set(Some((f32::from(bounds.top()), f32::from(bounds.bottom()))));
            },
            |_, _, _, _| (),
        )
        .absolute()
        .left_0()
        .top_0()
        .size_full();
        hit.child(marker).tooltip(move |window, cx| {
            let at = f32::from(window.mouse_position().y);
            let (top, bottom) = row.get().unwrap_or((at, at));
            let gap = crate::ui_text::hint_insets(top, bottom, at);
            cx.new(|_| Self {
                title,
                message: message.clone(),
                face,
                light,
                gap,
                arrival: (!quiet).then(Instant::now),
            })
            .into()
        })
    }
}
impl Render for Hint {
    fn render(&mut self, w: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let mut opacity = 1.;
        if let Some(start) = self.arrival {
            let t = (start.elapsed().as_secs_f32() / 0.14).min(1.);
            opacity = 1. - (1. - t).powi(3);
            if t < 1. { w.request_animation_frame(); }
            else { self.arrival = None; }
        }
        let rich = self.title.is_some();
        let title_color = if self.light { 0x102541 } else { 0xf4f9ff };
        let body_color = if self.light { 0x405773 } else { 0xc1d4e9 };
        let root = div()
            .max_w(px(if rich { 280. } else { 260. }))
            .px(px(if rich { 10. } else { 8. }))
            .py(px(if rich { 8. } else { 6. }))
            .rounded(px(14.))
            .shadow_md()
            .border_1()
            .border_color(rgba(if self.light { 0xc3d7e8ff } else { 0xc3e6ff47 }))
            .bg(if self.light {
                wash(145., 0xffffffff, 0xe8f5ffff)
            } else {
                wash(145., 0x23415fff, 0x142946ff)
            })
            .font_family(self.face)
            .text_color(rgb(title_color))
            .text_size(px(12.))
            .line_height(px(17.));
        let card = if let Some(title) = self.title {
            root.flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .max_w(px(258.))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(
                    div()
                        .max_w(px(258.))
                        .text_color(rgb(body_color))
                        .child(self.message.clone()),
                )
        } else {
            root.child(self.message.clone())
        };
        div().opacity(opacity).pt(px(self.gap.0)).pb(px(self.gap.1)).child(card)
    }
}
impl Ui {
    fn hint(&self, key: &str) -> Option<&'static str> {
        Some(match key {
            "flag:zapretBoot" => {
                "Служба Windows запускается до входа в систему. Явная остановка Zapret приостанавливает автозапуск до следующего ручного запуска."
            }
            "flag:startZapret" | "flag:startTelegram" | "flag:startVpn"
                if self.extra.desk.autorun != Some(true) =>
            {
                "Для запуска выбранных компонентов при входе в Windows включите автозапуск Nespamfix."
            }
            "services-recheck" => "Повторно проверить Nespamfix, оба поколения Zapret и TgWsProxy.",
            "offer-versions" => "Открыть менеджер обновлений и посмотреть все версии компонентов.",
            "conflicts" => "Показать сетевые программы, которые могут влиять на подключение.",
            "ack-conflicts" => "Скрыть это предупреждение до следующего изменения списка.",
            k if k.starts_with("review-group-") => {
                "Выбрать или снять выбор со всей группы процессов"
            }
            k if k.starts_with("review-family-") => "Показать или скрыть процессы",
            "service-menu" => "Действия с сервисами · Shift+F10",
            "service-run" if self.scene.flow.start.is_some() => "Отменить запуск",
            "service-run" if self.power_action() == scenario::MainAction::Stop => "Остановить сервисы по сценарию",
            "service-run" if self.power_action() == scenario::MainAction::Settings => "Выбрать компоненты для запуска",
            "service-run" if self.power_action() == scenario::MainAction::Vpn && self.vpn_active => "Отключить VPN",
            "service-run" if self.flag("fullMode") => "При запуске проверим сеть и версии компонентов",
            "service-run" => "Запуск и остановка по настроенному сценарию",
            "service-action:restart-z" => "Перезапустить Zapret",
            "service-action:restart-tg" => "Перезапустить TgWsProxy",
            "tray:restart" | "service-action:restart" => {
                "Остановить службы этой копии и запустить выбранные компоненты. VPN останется подключённым."
            }
            "tray:stop" | "service-action:stop" => {
                "Выполнить схему выключения. Без схемы остановятся Zapret и TgWsProxy этой копии."
            }
            k if k.starts_with("dns-forget-") => "Убрать из своих DNS",
            k if k.starts_with("dns-item-") => "Открыть сведения о сервере",
            k if k.starts_with("update-versions-") => "Выбрать версию компонента",
            "home" => "На главный экран",
            "back" => "Назад",
            k if k.starts_with("backup-delete-") => "Удалить копию",
            k if k.starts_with("backup-preview-") => {
                "Сравнить с текущими данными и выбрать восстановление"
            }
            "min" => "Свернуть",
            "close" => "Закрыть",
            "exit" if self.tray.is_some() => "Свернуть в трей",
            "exit" => "Свернуть окно",
            "settings" => "Настройки",
            "vpnprefs" => "Настройки VPN",
            "tg-config" => "Настройки TgWsProxy",
            "group0" => "Службы",
            "group1" => "Запуск",
            "group2" => "Оформление",
            "group3" => "Интерфейс",
            "group4" => "Данные",
            "group5" => "О Nespamfix",
            "clear-search" | "clear-faq" => "Очистить",
            "refresh" => "Обновить подписку",
            "refresh-apps" => "Обновить список программ",
            _ if key.starts_with("sub-site:") => "Открыть сайт подписки",
            _ if key.starts_with("sub-remove:") => "Удалить из списка",
            _ if key.starts_with("sub-refresh:") => "Обновить подписку",
            _ if key.starts_with("sub-ping:") => "Проверить пинг через сервер VPN",
            _ if key.starts_with("tree:") => "Показать процессы приложения",
            "server-search" => "Найти сервер",
            "server-tools" => "Добавить подписку и настроить подключение",
            "ping" => "Проверить пинг",
            "speed" if self.scene.meter.busy() => "Измеряю скорость и задержку…",
            "speed" if self.recovering || self.guard == Some(true) && !self.vpn_active => {
                "Замер приостановлен до восстановления подключения"
            }
            "speed" if self.scene.meter.reading.short_upload => {
                "Повторить замер. Отдача оценена по 128 КиБ"
            }
            "speed" if self.flag("reduceMotion") => "Автозамер выключен. Нажмите для проверки",
            "speed" => "Измерить скорость и задержку",
            "split-help" => "Туннель и приложения",
            "find-exe" => "Выбрать программу",
            "copyport" => "Копировать адрес прокси",
            "switchvpn" if self.vpn_active => "Отключить VPN",
            "switchvpn" => "Включить VPN",
            "ed-default" => "Вернуть размер шрифта 12,5 · Ctrl+0",
            "ed-less" => "Уменьшить размер шрифта · Ctrl и колесо вниз",
            "ed-more" => "Увеличить размер шрифта · Ctrl и колесо вверх",
            "ed-folder" => "Открыть расположение",
            "mod-menu" => "Действия с файлом",
            "open-log" if self.scene.log_slide.open() => "Свернуть лог",
            "open-log" => "Развернуть лог",
            "audio:reset" => "Вернуть стандартные звуки",
            k if k.starts_with("audio:") && k.ends_with(":prev") => "Предыдущий",
            k if k.starts_with("audio:") && k.ends_with(":next") => "Следующий",
            k if k.starts_with("audio:") && k.ends_with(":play") => "Послушать",
            _ => return None,
        })
    }
}
