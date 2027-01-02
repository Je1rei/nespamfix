impl Board<'_, '_, '_> {
    fn availability(&mut self, r: &diagnostics::overview::Overview, w: f32, mut y: f32) -> f32 {
        use diagnostics::overview::{CLIENTS, DCS};
        let u = self.ui;
        let amber = 0xeab308;
        let red = 0xef6262;
        let count = r.responding();
        let proxy = r.using_proxy() || u.tg_owned;
        let (tg, detail, color) = match count {
            0 if proxy => (
                "Telegram · запущен TgWsProxy".to_string(),
                "Напрямую дата-центры недоступны. Работу через прокси проверьте в Telegram.",
                amber,
            ),
            0 => (
                "Telegram · нет прямого соединения".into(),
                "Ни один из пяти дата-центров не ответил на прямое подключение.",
                red,
            ),
            5 => (
                "Telegram · все дата-центры доступны".into(),
                "На каждом сервере ответил хотя бы один порт. Задержка и доступные порты показаны ниже.",
                GREEN,
            ),
            n => (
                format!("Telegram · доступны {n} из 5 дата-центров"),
                "Часть серверов не ответила напрямую. Проверьте подключения в таблице ниже.",
                amber,
            ),
        };
        let success = |k: &str| u.checks.iter().any(|(name, _, ok)| name == k && *ok);
        let udp = success("UDP · Cloudflare") || success("UDP · Google");
        let gateway = success("Discord · шлюз") && success("Discord · события WebSocket");
        let media = success("Discord · медиа");
        let (discord, voice, dot) = if !gateway {
            (
                "Discord · ошибка подключения",
                "Нет подтверждённого ответа шлюза или канала событий. Подробности ниже.",
                red,
            )
        } else if !media {
            (
                "Discord · проблема с медиа",
                "Шлюз отвечает, тестовое изображение не загрузилось.",
                amber,
            )
        } else if !udp {
            (
                "Discord · проверьте UDP",
                "Веб-сервисы отвечают. Два контрольных сервера UDP не ответили.",
                amber,
            )
        } else {
            (
                "Discord · шлюз и медиа доступны",
                "UDP проходит до контрольного сервера. Голос и стрим можно проверить только в самом Discord.",
                GREEN,
            )
        };
        self.section(8., y, "ИТОГ");
        y += 21.;
        let h = if w < 670. { 77. } else { 63. };
        self.card(0., y, w, 2. * h);
        for (i, (icon, title, note, dot)) in [
            ("TelegramLogoIcon", tg, detail, color),
            ("DiscordLogoIcon", discord.into(), voice, dot),
        ]
        .into_iter()
        .enumerate()
        {
            let line = y + i as f32 * h;
            if i != 0 {
                self.line(48., line, w - 63.)
            }
            self.icon(15., line + h * 0.5 - 10., 20., icon);
            self.title(49., line + 9., w - 90., title);
            self.body(49., line + 29., w - 93., h - 31., note);
            self.panel(w - 24., line + h * 0.5 - 4., 8., 8., 4., dot)
        }
        y += 2. * h + 19.;
        self.section(8., y, "ПРИЛОЖЕНИЯ");
        y += 21.;
        self.card(0., y, w, 164.);
        for (i, (label, icon)) in CLIENTS.iter().enumerate() {
            let row = y + i as f32 * 41.;
            if i > 0 {
                self.line(49., row, w - 65.)
            }
            self.icon(16., row + 11., 18., *icon);
            self.title(49., row + 11., w * 0.4 - 56., *label);
            let name = r.apps.and_then(|a| a[i]);
            let (dot, text) = if r.apps.is_none() {
                (GRAY, "Нет данных")
            } else if name.is_some() {
                (GREEN, "Запущено")
            } else {
                (GRAY, "Не запущено")
            };
            self.sub(w * 0.43, row + 13., w * 0.54 - 137., name.unwrap_or(""));
            self.panel(w - 126., row + 17., 7., 7., 3.5, dot);
            self.label(
                w - 110.,
                row + 12.,
                103.,
                text,
                12.,
                if dot == GREEN { GREEN } else { TEXT },
                false,
            );
        }
        y += 183.;
        self.section(8., y, "СЕРВЕРЫ TELEGRAM");
        y += 21.;
        let cols = if w < 520. {
            2
        } else if w < 696. {
            3
        } else {
            5
        };
        let cw = (w - 8. - (cols + 1) as f32 * 8.) / cols as f32;
        let grid = 12. + 5usize.div_ceil(cols) as f32 * 124.;
        self.card(0., y, w, grid + if proxy { 47. } else { 0. });
        for (i, dc) in r.centers.iter().enumerate() {
            let x = 12. + (i % cols) as f32 * (cw + 8.);
            let top = y + 10. + (i / cols) as f32 * 124.;
            let ms = dc.fastest();
            let ports = dc.ms.iter().flatten().count();
            let tint = match ms {
                None => red,
                Some(_) if ports < 3 => amber,
                Some(0..=100) => GREEN,
                Some(101..=200) => amber,
                _ => red,
            };
            self.surface(x, top, cw, 116., 14., BG, 1., LINE);
            self.title(x + 11., top + 8., cw - 36., format!("DC {}", i + 1));
            self.panel(x + cw - 20., top + 14., 7., 7., 3.5, tint);
            self.label(
                x + 11.,
                top + 31.,
                cw - 17.,
                std::net::Ipv4Addr::from(DCS[i]).to_string(),
                11.5,
                TEXT,
                false,
            );
            self.label(
                x + 11.,
                top + 51.,
                cw - 17.,
                ms.map(|n| format!("{n} мс"))
                    .unwrap_or_else(|| "Недоступен".into()),
                12.5,
                tint,
                true,
            );
            self.sub(
                x + 11.,
                top + 71.,
                cw - 16.,
                format!("Портов · {ports} из 3"),
            );
            self.label(
                x + 11.,
                top + 91.,
                cw - 16.,
                if ports > 0 {
                    dc.ports()
                } else {
                    "443 · 80 · 5222".into()
                },
                11.5,
                TEXT,
                false,
            )
        }
        y += grid;
        if proxy {
            self.body(18.,y,w-36.,44.,"TgWsProxy запущен. Здесь показаны прямые подключения к дата-центрам. Через прокси результат может отличаться.");
            y += 47.
        }
        y += 19.;
        self.section(8., y, "ВАЖНО");
        y += 21.;
        self.card(0., y, w, 65.);
        self.icon(16., y + 21., 21., "Info");
        self.body(50.,y+12.,w-75.,51.,"Через TgWsProxy отправка файлов в Telegram иногда замедляется. Если загрузка фото или видео зависает, проверьте отправку через VPN.");
        y + 85.
    }
}
