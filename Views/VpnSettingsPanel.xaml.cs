using System.IO;
using System.Text.Json;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Animation;
using NetFix.Models;
using NetFix.Services;
using NetFix.Services.Vpn;

namespace NetFix.Views;

internal partial class VpnSettingsPanel : System.Windows.Controls.UserControl
{
    private enum Page { General, Tunnel, Apps }
    private sealed record HelperRow(string Name, string? ImagePath, int? Pid)
    {
        public string Status => Pid is int id ? $"PID {id}" : "Не запущен";
    }
    private sealed record AppRow(string Key, string[] Names, string DisplayName, ImageSource? Icon,
        bool? InitialSelection, int Running, HelperRow[] Children, bool InitiallyExpanded, string SearchLabels)
    {
        public string Label { get; set; } = DisplayName;
        public bool? Selected { get; set; } = InitialSelection;
        public bool Expanded { get; set; } = InitiallyExpanded;
        public string Executables { get; } = string.Join(", ", Names);
        public bool HasChildren => Children.Length > 0;
        public string Details => Running == 0
            ? (HasChildren ? $"Не запущено · известных помощников: {Children.Length}" : "Сейчас не запущено")
            : $"В группе: {Running} · дочерних: {Children.Count(item => item.Pid.HasValue)}";
    }

    private readonly VpnRuntime _runtime = VpnRuntime.Instance;
    private readonly HashSet<string> _selectedApps = new(StringComparer.OrdinalIgnoreCase);
    private readonly Dictionary<string, string> _applicationFiles = new(StringComparer.OrdinalIgnoreCase);
    private Dictionary<string, VpnAppPreview> _previews = new(StringComparer.OrdinalIgnoreCase);
    private VpnApplication[] _catalog = [];
    private AppRow[] _appRows = [];
    private ProcessItemModel[] _running = [];
    private ILookup<int, VpnProcessTree.ChildProcess>? _children;
    private readonly HashSet<string> _expandedApps = new(StringComparer.OrdinalIgnoreCase);
    private Page _page;
    private bool _busy;
    private bool _protectionConnected;
    private bool _protectionArmed;
    private bool _killSwitchPreference;
    private bool _loadingApps;
    private VpnRoutingProfile? _importedRouting;
    private VpnSubscription? _activeSubscription;
    private static readonly int[] SubscriptionIntervals = [1, 2, 6, 12];

    public event EventHandler? CloseRequested;
    public event EventHandler? PageChanged;
    public Func<bool, CancellationToken, Task<string>>? ApplyKillSwitch { get; set; }
    public Func<CancellationToken, Task<string>>? ReleaseKillSwitch { get; set; }
    public CancellationToken Lifetime { get; set; }
    public bool IsBusy => _busy;
    internal string CurrentTitle => _page switch { Page.Tunnel => "Туннель", Page.Apps => "Приложения", _ => "Настройки VPN" };

    public VpnSettingsPanel() => InitializeComponent();

    private bool _editingDirect;
    private VpnAppSelection _otherSelection = new([], [], []);

    private void LoadSelection(VpnAppSelection selection)
    {
        _selectedApps.Clear();
        _selectedApps.UnionWith(selection.Applications);
        _applicationFiles.Clear();
        foreach (var (name, path) in selection.Files)
        {
            if (_selectedApps.Contains(name) && VpnApplications.IsLocalExecutable(path) &&
                string.Equals(name, Path.GetFileName(path), StringComparison.OrdinalIgnoreCase))
                _applicationFiles[name] = path;
        }
        _previews = new(selection.Previews ?? [], StringComparer.OrdinalIgnoreCase);
    }

    public void Open(VpnOptions options)
    {
        _editingDirect = options.EditingDirect;
        _otherSelection = options.OtherSelection ?? new([], [], []);
        LoadSelection(new(options.Applications, options.ApplicationFiles, options.AppPreviews));
        _appRows = [];
        _running = [];
        _children = null;
        Dns.SelectedIndex = options.DnsProvider == VpnDnsProvider.Google ? 1 : 0;
        Mtu.SelectedIndex = options.TunnelMtu == 1280 ? 1 : 0;
        SniffDomains.IsChecked = options.SniffDomains;
        _killSwitchPreference = options.KillSwitchEnabled;
        SubscriptionRules.IsChecked = options.UseSubscriptionRules;
        AutoUpdateSubscriptions.IsChecked = options.AutoUpdateSubscriptions;
        int interval = Array.IndexOf(SubscriptionIntervals, options.SubscriptionUpdateHours);
        SubscriptionInterval.SelectedIndex = interval < 0 ? 2 : interval;
        _importedRouting = options.ImportedRouting;
        ApplySubscription(options);
        RoutingInput.Clear();
        RoutingImport.Visibility = Visibility.Collapsed;
        DirectRules.Text = string.Join(Environment.NewLine, options.Direct);
        ProxyRules.Text = string.Join(Environment.NewLine, options.Proxy);
        BlockRules.Text = string.Join(Environment.NewLine, options.Block);
        SplitApps.IsChecked = options.AppMode != VpnAppMode.All;
        UpdateAppModeSegment(false);
        AppSearch.Clear();
        SetFeedback("");
        ShowPage(Page.General);
    }

    public VpnOptions Read(VpnOptions current)
    {
        if (AppMode == VpnAppMode.OnlySelected && _selectedApps.Count == 0)
        {
            ShowPage(Page.Apps);
            throw new InvalidDataException("Выберите хотя бы одно приложение для режима «Выбранные через VPN».");
        }

        var selection = CaptureSelection();
        return current with
        {
            AppMode = AppMode,
            DirectSelectedWhenDisabled = AppMode == VpnAppMode.All && _editingDirect,
            OtherSelection = _otherSelection,
            Applications = selection.Applications,
            ApplicationFiles = selection.Files,
            AppPreviews = selection.Previews,
            Direct = Rules(DirectRules.Text), Proxy = Rules(ProxyRules.Text), Block = Rules(BlockRules.Text),
            DnsProvider = Dns.SelectedIndex == 1 ? VpnDnsProvider.Google : VpnDnsProvider.Cloudflare,
            TunnelMtu = Mtu.SelectedIndex == 1 ? 1280 : 1500,
            SniffDomains = SniffDomains.IsChecked == true,
            KillSwitchEnabled = _killSwitchPreference,
            UseSubscriptionRules = SubscriptionRules.IsChecked == true,
            AutoUpdateSubscriptions = AutoUpdateSubscriptions.IsChecked == true,
            SubscriptionUpdateHours = SubscriptionIntervals[Math.Max(0, SubscriptionInterval.SelectedIndex)],
            ImportedRouting = _importedRouting,
        };
    }

    internal static string ModeLabel(VpnAppMode mode) => mode switch
    {
        VpnAppMode.OnlySelected => "Только выбранные",
        VpnAppMode.ExceptSelected => "Все, кроме выбранных",
        _ => "Все приложения",
    };

    private VpnAppMode AppMode => SplitApps.IsChecked != true ? VpnAppMode.All
        : _editingDirect ? VpnAppMode.ExceptSelected : VpnAppMode.OnlySelected;

    private static string[] Rules(string text) => text.Split(
        ['\r', '\n'], StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);

    public void ApplySubscription(VpnOptions options)
    {
        _activeSubscription = VpnProfiles.SubscriptionFor(options);
        RenderRouting();
    }

    private void RenderRouting()
    {
        var route = _importedRouting ?? _activeSubscription?.Routing;
        bool legacy = _activeSubscription is { } subscription &&
            subscription.Direct.Length + subscription.Proxy.Length + subscription.Block.Length > 0;
        bool hasProfile = route is not null || legacy;
        var title = route?.Name ?? (legacy ? "Правила подписки" : "Профиль не добавлен");
        RoutingName.Text = title;
        RoutingSummary.Text = !hasProfile ? title : $"{title} · {(SubscriptionRules.IsChecked == true ? "вкл." : "выкл.")}";
        RoutingSummary.ToolTip = RoutingSummary.Text;
        SubscriptionRules.IsEnabled = hasProfile;
        RoutingDescription.Text = route is not null
            ? $"{(_importedRouting is not null ? "Импортирован вручную" : "Из подписки выбранного сервера")} · правил: {route.Direct.Length + route.Proxy.Length + route.Block.Length}"
            : legacy ? "Из подписки выбранного сервера." : "Импортируйте профиль Happ или обновите подписку, которая его передаёт.";
        ForgetRoutingButton.Visibility = _importedRouting is null ? Visibility.Collapsed : Visibility.Visible;
    }

    private void RoutingEnabled_Click(object sender, RoutedEventArgs e) => RenderRouting();

    private void ShowRoutingImport_Click(object sender, RoutedEventArgs e)
    {
        RoutingImport.Visibility = RoutingImport.Visibility == Visibility.Visible ? Visibility.Collapsed : Visibility.Visible;
        if (RoutingImport.Visibility == Visibility.Visible) RoutingInput.Focus();
    }

    private void ImportRouting_Click(object sender, RoutedEventArgs e)
    {
        try
        {
            _importedRouting = VpnProfiles.ParseRouting(RoutingInput.Text);
            SubscriptionRules.IsChecked = true;
            RoutingInput.Clear();
            RoutingImport.Visibility = Visibility.Collapsed;
            RenderRouting();
            SetFeedback("Профиль импортирован.");
        }
        catch (Exception ex) when (ex is InvalidDataException or JsonException)
        {
            SetFeedback("Вставьте полную ссылку Happ или JSON профиля.");
        }
    }

    private void ForgetRouting_Click(object sender, RoutedEventArgs e)
    {
        _importedRouting = null;
        RenderRouting();
        SetFeedback("Импортированный профиль удалён.");
    }

    private void ShowPage(Page page)
    {
        _page = page;
        General.Visibility = page == Page.General ? Visibility.Visible : Visibility.Collapsed;
        Tunnel.Visibility = page == Page.Tunnel ? Visibility.Visible : Visibility.Collapsed;
        Scroll.Visibility = page == Page.Apps ? Visibility.Collapsed : Visibility.Visible;
        Apps.Visibility = page == Page.Apps ? Visibility.Visible : Visibility.Collapsed;
        AppModeSummary.Text = ModeLabel(AppMode);
        RenderProtection();
        Scroll.ScrollToTop();
        PageChanged?.Invoke(this, EventArgs.Empty);
    }

    public void UpdateProtection(bool connected, bool armed)
    {
        _protectionConnected = connected;
        _protectionArmed = armed;
        RenderProtection();
    }

    private void RenderProtection()
    {
        bool supported = AppMode == VpnAppMode.OnlySelected;
        bool configured = supported && _killSwitchPreference;
        bool blocking = _protectionArmed && !_protectionConnected;
        KillSwitchToggle.IsChecked = configured;
        KillSwitchStatus.Text = !supported ? "Недоступен" : configured ? "Включён" : "Выключен";
        KillSwitchDescription.Text = supported
            ? "Только выбранные приложения и их дочерние процессы. Прямой выход запрещён даже по правилам подписки."
            : "Доступен только в режиме «Через VPN». При обрыве текущего режима трафик может пойти напрямую.";
        KillSwitchStatus.SetResourceReference(System.Windows.Controls.TextBlock.ForegroundProperty,
            !supported ? "BrushTextSecondary" : configured ? "BrushSuccess" : "BrushDanger");
        KillSwitchSessionStatus.Text = blocking ? "Блокировка активна."
            : _protectionConnected && configured != _protectionArmed
                ? (_protectionArmed ? "В текущем подключении защита активна." : "В текущем подключении защита выключена.")
                : "";
        KillSwitchSessionStatus.Visibility = KillSwitchSessionStatus.Text.Length == 0 ? Visibility.Collapsed : Visibility.Visible;
        KillSwitchSessionStatus.SetResourceReference(System.Windows.Controls.TextBlock.ForegroundProperty,
            blocking ? "BrushWarning" : "BrushTextSecondary");
        KillSwitchToggle.IsEnabled = supported && !_busy && ApplyKillSwitch is not null;
        DeferredSettingsNotice.Visibility = _protectionConnected ? Visibility.Visible : Visibility.Collapsed;
        ReleaseButton.Visibility = blocking ? Visibility.Visible : Visibility.Collapsed;
        ReleaseButton.IsEnabled = !_busy && blocking && ReleaseKillSwitch is not null;
    }

    public void SetFeedback(string message)
    {
        Feedback.Text = message;
        CoreVersion.Text = $"Xray {_runtime.CoreVersion}";
        DoneButton.IsEnabled = !_busy;
        UpdateButton.IsEnabled = !_busy && !_runtime.IsConnected;
        RenderProtection();
    }

    private async Task RunAsync(Func<CancellationToken, Task<string>> action)
    {
        if (_busy) return;
        _busy = true;
        SetFeedback("Выполняется…");
        try { SetFeedback(await action(Lifetime)); }
        catch (OperationCanceledException) { SetFeedback("Истекло время ожидания."); }
        catch (System.Net.Http.HttpRequestException) { SetFeedback("Не удалось связаться с сервером."); }
        catch (Exception ex) { SetFeedback(ex.Message); }
        finally
        {
            _busy = false;
            SetFeedback(Feedback.Text);
        }
    }

    private void GoServers_Click(object sender, RoutedEventArgs e)
    {
        if (!_busy) CloseRequested?.Invoke(this, EventArgs.Empty);
    }

    private void Done_Click(object sender, RoutedEventArgs e) => GoServers_Click(sender, e);
    private void GoGeneral_Click(object sender, RoutedEventArgs e) => ShowPage(Page.General);
    private void GoTunnel_Click(object sender, RoutedEventArgs e) => ShowPage(Page.Tunnel);

    private async void GoApps_Click(object sender, RoutedEventArgs e)
    {
        ShowPage(Page.Apps);
        BuildAppRows();
        RenderApps();
        await LoadAppsAsync();
    }

    internal bool TryNavigateBack()
    {
        if (_page == Page.General) return false;
        ShowPage(_page == Page.Apps ? Page.Tunnel : Page.General);
        return true;
    }

    private void BuildAppRows()
    {
        var running = _running.ToDictionary(group => group.AppKey, StringComparer.OrdinalIgnoreCase);
        var liveByPid = _children?.SelectMany(group => group).ToDictionary(item => item.Pid) ?? [];
        var installed = _catalog.ToLookup(app => GroupKey(app.Name), StringComparer.OrdinalIgnoreCase);
        _appRows = VpnProfiles.AppNames(_catalog.Select(app => app.Name).Concat(_selectedApps)
                .Concat(_running.SelectMany(group => group.ExecutableNames)))
            .GroupBy(GroupKey, StringComparer.OrdinalIgnoreCase)
            .Select(group =>
            {
                var names = group.Order(StringComparer.OrdinalIgnoreCase).ToArray();
                var live = running.GetValueOrDefault(group.Key);
                var installedApp = installed[group.Key].FirstOrDefault(app => app.Name.Equals(group.Key + ".exe", StringComparison.OrdinalIgnoreCase))
                    ?? installed[group.Key].FirstOrDefault(app => app.Icon is not null) ?? installed[group.Key].FirstOrDefault();
                var preview = _previews.GetValueOrDefault(group.Key);
                string label = live?.DisplayName ?? (installedApp is null ? preview?.Label ?? Path.GetFileNameWithoutExtension(names[0]) : AppLabel(installedApp));
                int selected = names.Count(_selectedApps.Contains);
                bool codex = group.Key == "codex" && names.Contains("codex.exe", StringComparer.OrdinalIgnoreCase);
                if (codex && _selectedApps.Contains("codex.exe")) selected = names.Length;
                var active = live is not null && _children is not null
                    ? VpnProcessTree.ListFamily(live.ProcessIds, _children, liveByPid, codex) : [];
                var children = active.Select(item => new HelperRow(item.Name, item.ImagePath, item.Pid))
                    .Concat((preview?.Helpers ?? []).Except(active.Select(item => item.Name), StringComparer.OrdinalIgnoreCase)
                        .Select(name => new HelperRow(name, null, null))).ToArray();
                var package = group.Key is "codex" or "chatgpt"
                    ? CodexFamily.PackageIconPath(live?.ExePath ?? installedApp?.Image ?? "") : null;
                var icon = package is null ? null : ConnectionAnalysisService.GetIconForProcess(package);
                return new AppRow(group.Key, names, label, icon ?? live?.Icon ?? installedApp?.Icon ?? preview?.RestoreIcon(),
                    selected == names.Length ? true : selected == 0 ? false : null,
                    live?.ProcessIds.Count ?? 0, children, _expandedApps.Contains(group.Key) && children.Length > 0,
                    string.Join("\n", installed[group.Key].Select(item => item.DisplayName).Concat(children.Select(item => item.Name))));
            }).ToArray();
        foreach (var sameName in _appRows.GroupBy(row => row.DisplayName, StringComparer.CurrentCultureIgnoreCase)
                     .Where(group => group.Count() > 1))
            foreach (var row in sameName)
            {
                var file = row.Names.FirstOrDefault(name => name.Equals(row.Key + ".exe", StringComparison.OrdinalIgnoreCase))
                    ?? row.Names[0];
                row.Label = $"{row.DisplayName} · {file}";
            }
    }

    private void RenderApps()
    {
        string search = AppSearch.Text.Trim();
        var visible = _appRows.Where(app => app.Executables.Contains(search, StringComparison.OrdinalIgnoreCase)
            || app.Label.Contains(search, StringComparison.CurrentCultureIgnoreCase)
            || app.SearchLabels.Contains(search, StringComparison.CurrentCultureIgnoreCase))
            .OrderByDescending(app => app.Selected != false).ThenByDescending(app => app.Running > 0)
            .ThenBy(app => app.Label, StringComparer.CurrentCultureIgnoreCase).ToArray();
        AppList.ItemsSource = visible;
        UpdateAppCount();
        UpdateAppListMessage();
    }

    private void UpdateAppListMessage()
    {
        NoApps.Text = _loadingApps ? "Загружаю список приложений…" : AppList.Items.Count == 0 ? "Приложения не найдены." : "";
        NoApps.Visibility = NoApps.Text.Length == 0 ? Visibility.Collapsed : Visibility.Visible;
    }

    private static string GroupKey(string executable) => ConnectionAnalysisService.NormalizeAppKey(Path.GetFileNameWithoutExtension(executable));

    private void UpdateAppCount() => AppCount.Text = $"Выбрано: {_selectedApps.Select(GroupKey).Distinct(StringComparer.OrdinalIgnoreCase).Count()}";

    private static string AppLabel(VpnApplication app) => string.IsNullOrWhiteSpace(app.DisplayName)
        ? Path.GetFileNameWithoutExtension(app.Name) : app.DisplayName;

    private async Task LoadAppsAsync(bool refresh = false)
    {
        if (_loadingApps) return;
        _loadingApps = true;
        RefreshAppsButton.IsEnabled = false;
        UpdateAppListMessage();
        try
        {
            RememberSelectedRows(_selectedApps.Select(GroupKey).ToHashSet(StringComparer.OrdinalIgnoreCase));
            var files = _applicationFiles.Values.Concat(_otherSelection.Files.Values).Distinct(StringComparer.OrdinalIgnoreCase).ToArray();
            void ShowRunning(ProcessItemModel[] running) => Dispatcher.InvokeAsync(() =>
            {
                if (!_loadingApps || Lifetime.IsCancellationRequested || _page != Page.Apps) return;
                _running = running;
                BuildAppRows();
                RenderApps();
            });
            (_catalog, _running, _children) = await Task.Run(
                () => VpnApplications.Scan(files, true, refresh, ShowRunning), Lifetime);
            BuildAppRows();
        }
        catch (OperationCanceledException) { }
        catch (Exception) { SetFeedback("Не удалось обновить список. Можно добавить .exe вручную."); }
        finally { _loadingApps = false; RefreshAppsButton.IsEnabled = true; RenderApps(); }
    }

    private VpnAppSelection CaptureSelection()
    {
        var selectedGroups = _selectedApps.Select(GroupKey).ToHashSet(StringComparer.OrdinalIgnoreCase);
        RememberSelectedRows(selectedGroups);
        return new(_selectedApps.Order(StringComparer.OrdinalIgnoreCase).ToArray(),
            _applicationFiles.Where(item => _selectedApps.Contains(item.Key))
                .ToDictionary(item => item.Key, item => item.Value, StringComparer.OrdinalIgnoreCase),
            _previews.Where(pair => selectedGroups.Contains(pair.Key))
                .ToDictionary(pair => pair.Key, pair => pair.Value, StringComparer.OrdinalIgnoreCase));
    }

    private void AppModeChoice_Click(object sender, RoutedEventArgs e)
    {
        SplitApps.IsChecked = true;
        bool direct = sender == ExceptSelected;
        if (direct != _editingDirect)
        {
            var previous = CaptureSelection();
            LoadSelection(_otherSelection);
            _otherSelection = previous;
            _editingDirect = direct;
            BuildAppRows();
            RenderApps();
        }
        UpdateAppModeSegment(true);
        AppModeSummary.Text = ModeLabel(AppMode);
        RenderProtection();
    }

    private void AppMode_Changed(object sender, RoutedEventArgs e)
    {
        AppModeSummary.Text = ModeLabel(AppMode);
        RenderProtection();
    }

    private void AppModeSegment_SizeChanged(object sender, SizeChangedEventArgs e) => UpdateAppModeSegment(false);

    private void UpdateAppModeSegment(bool animate)
    {
        if (AppModeSegment is null || AppModeSegmentShift is null) return;
        double target = _editingDirect ? 0 : AppModeSegment.ActualWidth / 2;
        double current = AppModeSegmentShift.X;
        AppModeSegmentShift.BeginAnimation(TranslateTransform.XProperty, null);
        AppModeSegmentShift.X = current;
        if (animate)
            AppModeSegmentShift.BeginAnimation(TranslateTransform.XProperty,
                new DoubleAnimation(current, target, TimeSpan.FromMilliseconds(160)) { EasingFunction = new QuadraticEase { EasingMode = EasingMode.EaseOut } });
        else AppModeSegmentShift.X = target;
        DirectModeLabel.Foreground = (System.Windows.Media.Brush)FindResource(_editingDirect ? "BrushOnPrimary" : "BrushTextSecondary");
        VpnModeLabel.Foreground = (System.Windows.Media.Brush)FindResource(_editingDirect ? "BrushTextSecondary" : "BrushOnPrimary");
    }

    private void AppSearch_Changed(object sender, RoutedEventArgs e)
    {
        if (_page == Page.Apps) RenderApps();
    }
    private async void RefreshApps_Click(object sender, RoutedEventArgs e) => await LoadAppsAsync(refresh: true);

    private void AppsHelp_Click(object sender, RoutedEventArgs e)
    {
        if (AppsHelp.ToolTip is not System.Windows.Controls.ToolTip tip || tip.IsOpen) return;
        tip.PlacementTarget = AppsHelp;
        tip.Placement = System.Windows.Controls.Primitives.PlacementMode.Bottom;
        tip.IsOpen = true;
    }

    private void AppsHelp_Close(object sender, RoutedEventArgs e)
    {
        if (AppsHelp.ToolTip is System.Windows.Controls.ToolTip tip) tip.IsOpen = false;
    }

    private void AppDetails_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not System.Windows.Controls.Primitives.ToggleButton { Tag: AppRow row } toggle) return;
        row.Expanded = toggle.IsChecked == true;
        if (row.Expanded) _expandedApps.Add(row.Key);
        else _expandedApps.Remove(row.Key);
    }

    private void RememberSelectedRows(HashSet<string> selectedGroups)
    {
        foreach (var row in _appRows.Where(row => selectedGroups.Contains(row.Key)))
        {
            RememberPaths(row);
            _previews[row.Key] = VpnAppPreview.Capture(row.DisplayName, row.Icon,
                row.Children.Select(child => child.Name), _previews.GetValueOrDefault(row.Key));
        }
    }

    private void RememberPaths(AppRow row)
    {
        var live = _running.FirstOrDefault(group => string.Equals(group.AppKey, row.Key, StringComparison.OrdinalIgnoreCase));
        foreach (var name in row.Names.Where(_selectedApps.Contains))
        {
            if (_applicationFiles.TryGetValue(name, out var saved) && File.Exists(saved)) continue;
            var path = live?.ExecutablePaths.FirstOrDefault(file => VpnApplications.IsLocalExecutable(file)
                && string.Equals(Path.GetFileName(file), name, StringComparison.OrdinalIgnoreCase))
                ?? _catalog.FirstOrDefault(app => string.Equals(app.Name, name, StringComparison.OrdinalIgnoreCase))?.Image;
            if (path is not null) _applicationFiles[name] = path;
        }
    }

    private void App_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not System.Windows.Controls.CheckBox { Tag: AppRow row } checkbox) return;
        bool select = row.Selected != true;
        if (select)
        {
            if (row.Key == "codex" && row.Names.Contains("codex.exe", StringComparer.OrdinalIgnoreCase))
            {
                _selectedApps.ExceptWith(row.Names);
                _selectedApps.Add("Codex.exe");
            }
            else _selectedApps.UnionWith(row.Names);
            RememberPaths(row);
            SplitApps.IsChecked = true;
        }
        else _selectedApps.ExceptWith(row.Names);
        row.Selected = select;
        checkbox.SetCurrentValue(System.Windows.Controls.Primitives.ToggleButton.IsCheckedProperty, select);
        UpdateAppCount();
    }

    private async void BrowseApp_Click(object sender, RoutedEventArgs e)
    {
        var dialog = new Microsoft.Win32.OpenFileDialog
        {
            Title = "Выберите исполняемый файл",
            Filter = "Приложения Windows (*.exe)|*.exe",
            CheckFileExists = true,
        };
        if (dialog.ShowDialog(Window.GetWindow(this)) != true) return;
        var name = Path.GetFileName(dialog.FileName);
        if (VpnProfiles.AppNames([name]).Length == 0)
        {
            SetFeedback("Это имя файла не поддерживается для фильтра приложений.");
            return;
        }
        _selectedApps.Add(name);
        SplitApps.IsChecked = true;
        AppSearch.Clear();
        if (VpnApplications.IsLocalExecutable(dialog.FileName))
        {
            _applicationFiles[name] = dialog.FileName;
            var selected = await Task.Run(() => VpnApplications.Describe(dialog.FileName));
            _catalog = [selected, .. _catalog.Where(app => app.Image != selected.Image)];
        }
        BuildAppRows();
        RenderApps();
    }

    private async void KillSwitch_Click(object sender, RoutedEventArgs e)
    {
        bool enabled = KillSwitchToggle.IsChecked == true;
        if (_busy || AppMode != VpnAppMode.OnlySelected || ApplyKillSwitch is not { } apply)
        {
            RenderProtection();
            return;
        }

        await RunAsync(async token =>
        {
            string message = await apply(enabled, token);
            _killSwitchPreference = enabled;
            return message;
        });
    }

    private async void Release_Click(object sender, RoutedEventArgs e)
    {
        if (_protectionArmed && !_protectionConnected && ReleaseKillSwitch is { } release)
            await RunAsync(release);
    }

    private async void Update_Click(object sender, RoutedEventArgs e) => await RunAsync(_runtime.UpdateAsync);

}
