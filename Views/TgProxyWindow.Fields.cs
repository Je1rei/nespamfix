using System.Security.Cryptography;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Windows;
using NetFix.Services;
using C = System.Windows.Controls;
using static NetFix.Services.TgProxyConfig;

namespace NetFix.Views;

public partial class TgProxyWindow
{
    static readonly (string Section, (string Key, string Label)[] Fields)[] Sections =
    [
        ("Подключение", [("host","IP-адрес"),("port","Порт"),("secret","Секрет • 32 символа")]),
        ("Дата-центры Telegram",[("dc_ip","Прямые адреса • по одному DC:IP на строку"),("force_test_dc","Тестовые дата-центры")]),
        ("Cloudflare Proxy",[("cfproxy","Использовать Cloudflare"),("h2","Медиа через HTTP/2"),
            ("cfproxy_user_domain_enabled","Свои домены"),("cfproxy_user_domain","Домены через запятую")]),
        ("Cloudflare Worker",[("cfproxy_worker_enabled","Использовать Worker"),("cfproxy_worker_domain","Домены Worker через запятую")]),
        ("Соединения",[("no_secure","Отключить TLS для Cloudflare и Worker"),("pool_size","Пул WebSocket • 0 отключает прямой маршрут"),("buf_kb","Буфер, КБ")]),
        ("Журнал",[("verbose","Подробный журнал"),("log_max_mb","Размер журнала, МБ")]),
        ("Приложение TgWsProxy",[("appearance","Тема"),("language","Язык"),("autostart","Запускать вместе с Nespamfix"),("check_updates","Проверять обновления")])
    ];

    void BuildFields(JsonObject o)
    {
        Fields.Children.Clear();
        _get.Clear();
        _controls.Clear();
        foreach (var (title, keys) in Sections)
        {
            if (!keys.Any(f => o.ContainsKey(f.Key))) continue;
            var section = Card(Fields, title);
            foreach (var (key, label) in keys)
                if (o.TryGetPropertyValue(key, out var node)) Field(section, key, label, node);
            if (title == "Подключение" && TelegramUrl(o) is string url)
            {
                var open = Button("Подключить Telegram", (_, _) =>
                {
                    if (_dirty) { Message("Сначала сохраните правки.", true); return; }
                    try
                    {
                        if (_file?.IsCurrent() == true) UserLauncher.Open(url);
                        else Message("Настройки изменились. Откройте «Все настройки» и нажмите «Загрузить заново».", true);
                    }
                    catch { Message("Не удалось открыть Telegram.", true); }
                });
                open.HorizontalAlignment = System.Windows.HorizontalAlignment.Right;
                open.Margin = new Thickness(0, 10, 0, 0);
                section.Children.Add(open);
            }
            if (title == "Приложение TgWsProxy")
            {
                section.Children.Add(Button("Проверить обновления", async (_, _) => await Work(async (_, ct) =>
                {
                    var v = await ComponentVersionService.GetLatestTgWsProxyVersionAsync().WaitAsync(ct);
                    return string.IsNullOrEmpty(v) ? "Не удалось проверить версию." : $"Последний выпуск TgWsProxy · {v}. Обновить можно в «Версии и откат».";
                })));
            }
        }
        var extra = o.Where(p => !_get.ContainsKey(p.Key)).ToArray();
        if (extra.Length > 0)
        {
            var section = Card(Fields, "Другие параметры");
            section.Children.Add(Text("Здесь могут остаться настройки старых версий TgWsProxy. Для списков и объектов используйте JSON."));
            foreach (var (key, value) in extra) Field(section, key, key, value);
        }
        Dependencies();
    }

    void Changed()
    {
        if (_building) return;
        _dirty = true;
        _confirm = false;
        SaveBtn.Content = "Сохранить";
        SaveBtn.IsEnabled = true;
        Message(RestartHint);
        Dependencies();
    }

    void Dependencies()
    {
        bool On(string name) => _controls.GetValueOrDefault(name) is C.CheckBox { IsChecked: true };
        void Enable(string key, bool value)
        {
            if (!_controls.TryGetValue(key, out var control)) return;
            control.IsEnabled = value;
            control.Opacity = value ? 1 : .5;
        }
        Enable("h2", On("cfproxy") && !On("no_secure") && !On("force_test_dc"));
        Enable("cfproxy_user_domain_enabled", On("cfproxy"));
        Enable("cfproxy_user_domain", On("cfproxy") && On("cfproxy_user_domain_enabled"));
        Enable("cfproxy_worker_domain", On("cfproxy_worker_enabled"));
    }

    void Field(C.StackPanel section, string key, string title, JsonNode? current)
    {
        if (Kind(current) == JsonValueKind.True)
        {
            var toggle = new C.CheckBox
            {
                Content = Text(title, true),
                Style = (Style)FindResource("SettingsSwitchRow"),
                IsChecked = key == "autostart" ? _autoAtRead : current!.GetValue<bool>(),
                ToolTip = key switch
                {
                    "h2" => "Общее соединение для медиа. Требует Cloudflare и TLS.",
                    "autostart" => "Для запуска при входе в Windows включите автозапуск Nespamfix.",
                    "no_secure" => "Без TLS соединения с Cloudflare и Worker пойдут через порт 80.",
                    _ => key
                }
            };
            toggle.Checked += (_, _) => Changed();
            toggle.Unchecked += (_, _) => Changed();
            section.Children.Add(toggle);
            _controls[key] = toggle;
            _get[key] = () => JsonValue.Create(toggle.IsChecked == true);
            return;
        }
        string initial = Display(key, current);
        var label = Text(title);
        label.Margin = new Thickness(0, 8, 0, 4);
        label.ToolTip = key;
        section.Children.Add(label);
        if (key == "appearance" && initial is "auto" or "light" or "dark")
        {
            Options(section, key, initial, [("auto", "Системная"), ("light", "Светлая"), ("dark", "Тёмная")]);
            return;
        }
        if (key == "language" && initial is "ru" or "en")
        {
            Options(section, key, initial, [("ru", "Русский"), ("en", "English")]);
            return;
        }
        if (new[] { "secret", "password", "token", "private_key", "api_key", "credential" }.Any(s => key.Contains(s, StringComparison.OrdinalIgnoreCase)))
        {
            var row = new C.DockPanel();
            var hidden = new C.PasswordBox
            {
                Password = initial,
                Background = System.Windows.Media.Brushes.Transparent,
                BorderThickness = new Thickness(0),
                Padding = new Thickness(10, 6, 10, 6),
                FontSize = 12,
                VerticalContentAlignment = VerticalAlignment.Center
            };
            hidden.SetResourceReference(ForegroundProperty, "BrushTextPrimary");
            hidden.SetResourceReference(C.PasswordBox.CaretBrushProperty, "BrushCaret");
            var border = new C.Border { Child = hidden, CornerRadius = new CornerRadius(16), BorderThickness = new Thickness(1), MinHeight = 36 };
            border.SetResourceReference(C.Border.BackgroundProperty, "BrushInputBackground");
            border.SetResourceReference(C.Border.BorderBrushProperty, "BrushBorderStrong");
            if (key == "secret")
            {
                var generate = Button("Создать", (_, _) => hidden.Password = Convert.ToHexString(RandomNumberGenerator.GetBytes(16)).ToLowerInvariant());
                var copy = Button("Копировать", (_, _) =>
                {
                    try { System.Windows.Clipboard.SetText(hidden.Password); Message("Секрет скопирован. Не передавайте его другим."); }
                    catch { Message("Буфер обмена занят.", true); }
                });
                foreach (var b in new[] { generate, copy }) { C.DockPanel.SetDock(b, C.Dock.Right); b.Margin = new Thickness(6, 0, 0, 0); row.Children.Add(b); }
            }
            hidden.PasswordChanged += (_, _) => Changed();
            row.Children.Add(border);
            section.Children.Add(row);
            _get[key] = () => ParseField(key, current, hidden.Password);
            _controls[key] = hidden;
            return;
        }
        bool multi = key == "dc_ip" || Kind(current) is JsonValueKind.Array or JsonValueKind.Object;
        var field = new C.TextBox
        {
            Text = initial,
            Style = (Style)FindResource("NfTextBox"),
            AcceptsReturn = multi,
            TextWrapping = multi ? TextWrapping.Wrap : TextWrapping.NoWrap,
            MinHeight = key == "dc_ip" ? 62 : 36,
            Tag = key == "dc_ip" ? "Например, 2:149.154.167.220" : ""
        };
        field.TextChanged += (_, _) => Changed();
        var container = new C.DockPanel();
        if (IsDomainKey(key))
        {
            var test = Button("Проверить", async (_, _) => await Work(async (_, ct) =>
            {
                var names = Items(field.Text);
                var tls = _controls.GetValueOrDefault("no_secure") is not C.CheckBox { IsChecked: true };
                var result = await TgProxyTests.CheckDomains(names, key == "cfproxy_worker_domain", tls, ct);
                return result;
            }));
            test.Margin = new Thickness(8, 0, 0, 0);
            C.DockPanel.SetDock(test, C.Dock.Right);
            container.Children.Add(test);
        }
        container.Children.Add(field);
        section.Children.Add(container);
        _controls[key] = container;
        _get[key] = () => ParseField(key, current, field.Text);
    }

    void Options(C.StackPanel panel, string key, string current, (string Id, string Text)[] options)
    {
        var grid = new System.Windows.Controls.Primitives.UniformGrid { Rows = 1 };
        List<C.Button> buttons = [];
        void Update()
        {
            foreach (var b in buttons)
            {
                bool active = (string)b.Tag == current;
                b.SetResourceReference(ForegroundProperty, active ? "BrushOnPrimary" : "BrushTextSecondary");
                var box = (C.Border)b.Parent;
                if (active) box.SetResourceReference(C.Border.BackgroundProperty, "BrushPrimaryFill");
                else box.Background = null;
            }
        }
        foreach (var (id, name) in options)
        {
            var b = new C.Button { Style = (Style)FindResource("SegmentOption"), Content = name, Tag = id, Height = 30 };
            b.Click += (_, _) => { current = id; Update(); Changed(); };
            grid.Children.Add(new C.Border { Child = b, CornerRadius = new CornerRadius(16) });
            buttons.Add(b);
        }
        var border = new C.Border { Child = grid, Padding = new Thickness(3), CornerRadius = new CornerRadius(19), BorderThickness = new Thickness(1) };
        border.SetResourceReference(C.Border.BorderBrushProperty, "BrushBorderStrong");
        border.SetResourceReference(C.Border.BackgroundProperty, "Nb_FF161616");
        panel.Children.Add(border);
        _get[key] = () => JsonValue.Create(current);
        Update();
    }
}
