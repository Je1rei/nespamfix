impl Board<'_, '_, '_> {
    fn support_panel(&mut self, tool: Tool) -> f32 {
        if tool == Tool::Support {
            self.strong(23., 20., 308., "Поддержать разработку", 18., FG);
            self.body(24.,56.,304.,75.,"Пожертвования идут разработчику оригинального NetFix из Перми. Выберите удобный способ.");
            self.card(17., 128., 317., 169.);
            for (i, (icon, title, note, action)) in [
                (
                    "Smartphone",
                    "СБП",
                    "Перевод по номеру телефона из любого банка",
                    "support-sbp",
                ),
                ("Gem", "TON", "Откроется Tonkeeper", "support-ton"),
            ]
            .into_iter()
            .enumerate()
            {
                let y = 128. + 84. * i as f32;
                if i > 0 {
                    self.line(33., y, 284.)
                }
                self.icon(33., y + 29., 22., icon);
                self.title(71., y + 14., 229., title);
                self.body(71., y + 37., 222., 39., note);
                self.icon(302., y + 34., 14., "ChevronRight");
                self.hit(19., y + 1., 312., 82., action)
            }
            self.outline(17., 316., 317., 36., "Закрыть", "support-exit");
            return 370.;
        }
        self.card(17., 16., 317., 138.);
        self.sub(33., 29., 240., "Номер телефона");
        self.strong(33., 49., 244., support403::PHONE, 18., FG);
        self.icon(292., 40., 18., "Copy");
        self.hit(24., 21., 304., 57., "support-phone");
        self.line(33., 83., 282.);
        self.sub(33., 93., 241., "Банк получателя");
        self.title(33., 116., 241., support403::BANK);
        // Keep an unscaled four-module margin and align all edges to device pixels.
        let scale = self.ui.scene.pixel_scale.max(1.);
        let pitch = (3.1 * scale).round().max(2.) / scale;
        let x = (19. * scale).round() / scale;
        let y = (180. * scale).round() / scale;
        self.add(
            rect(x, y, 41. * pitch, 41. * pitch)
                .rounded(px(9.))
                .bg(rgb(0xffffff)),
        );
        for &(col, row, n) in support403::QR {
            self.add(
                rect(
                    x + (4. + col as f32) * pitch,
                    y + (4. + row as f32) * pitch,
                    n as f32 * pitch,
                    pitch,
                )
                .bg(rgb(0x000000)),
            );
        }
        let left = x + 41. * pitch + 13.;
        self.title(left, y + 4., 334. - left, "QR-код Т-Банка");
        self.body(
            left,
            y + 31.,
            334. - left,
            110.,
            "Наведите камеру телефона, чтобы открыть страницу перевода. Сумму укажите сами.",
        );
        self.outline(
            17.,
            344.,
            317.,
            35.,
            "Открыть ссылку Т-Банка",
            "support-tbank",
        );
        self.outline(17., 391., 317., 35., "Назад", "support-project");
        447.
    }
}
