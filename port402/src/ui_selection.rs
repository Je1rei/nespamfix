// UI and scenario starts share the same gate. A preview is never a connect request.
impl Ui {
    fn repair_prompt(&mut self) {
        let message = if self.read_only_settings {
            "Не удалось прочитать файл настроек. Сохранить его отдельно и создать новые настройки? Подписки и моды останутся. При отмене запись настроек и запуск VPN останутся отключены."
        } else {
            "Повреждены настройки туннеля. Сохранить исходный файл отдельно и выбрать приложения заново? Киллсвитч будет включён для выбранных программ."
        };
        self.prompt(message, "repair-selection")
    }
    fn repair_selection(&mut self) {
        if !self.may_restore() {
            return;
        }
        let mut next = if self.read_only_settings {
            profile::defaults()
        } else {
            self.conf.clone()
        };
        next["routing"] = json!(Plan::initial());
        if let Err(e) = profile::preserve_settings().and_then(|_| self.write_settings(&next)) {
            self.log(e);
            return;
        }
        self.read_only_settings = false;
        self.conf = next;
        self.economy
            .store(self.flag("reduceMotion"), Ordering::Relaxed);
        self.show(Side::Routing);
        self.log("Старые настройки сохранены отдельно. Выберите приложения")
    }
    fn write_settings(&self, value: &Value) -> Result<(), String> {
        store::save(
            &store::root().join("settings.json"),
            &serde_json::to_vec_pretty(value).map_err(|_| "Не удалось сохранить настройки")?,
        )
    }
    fn commit_plan(&mut self, p: Plan) {
        let mut next = self.conf.clone();
        next["routing"] = json!(p);
        match Plan::read_settings(&next)
            .map_err(str::to_owned)
            .and_then(|_| self.write_settings(&next))
        {
            Ok(()) => self.conf = next,
            Err(e) => self.log(e),
        }
    }
    fn editable_plan(&mut self) -> Option<Plan> {
        if !self.read_only_settings
            && let Ok(plan) = Plan::read_settings(&self.conf)
        {
            return Some(plan);
        }
        self.repair_prompt();
        None
    }
    fn ready_plan(&mut self, interactive: bool) -> Option<Plan> {
        if self.read_only_settings || Plan::read_settings(&self.conf).is_err() {
            if interactive {
                self.repair_prompt()
            } else {
                self.log("Запуск отменён. Проверьте настройки туннеля")
            }
            return None;
        }
        match Plan::connection_plan(&self.conf) {
            Ok(p) => Some(p),
            Err(msg) => {
                if interactive {
                    self.show(Side::Routing)
                }
                self.log(msg);
                None
            }
        }
    }
}
