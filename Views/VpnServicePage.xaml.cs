using System.Net.Http;
using System.ComponentModel;
using System.IO;
using System.Diagnostics;
using System.Windows;
using System.Windows.Automation.Peers;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Threading;
using NetFix.Services;
using NetFix.Services.Vpn;
using ButtonBase = System.Windows.Controls.Primitives.ButtonBase;

namespace NetFix.Views;

internal partial class VpnServicePage : System.Windows.Controls.UserControl
{
    private sealed class ServerRow(string link, bool selected, bool connected, bool standalone) : INotifyPropertyChanged
    {
        private readonly (string Name, System.Windows.Media.Imaging.BitmapSource? Flag) _label = VpnServerLabel.Read(VpnProfiles.DisplayName(link));
        private string? _latency;
        public event PropertyChangedEventHandler? PropertyChanged;
        public string Link { get; } = link;
        public bool IsStandalone => standalone;
        public bool Selected { get; private set; } = selected;
        public string Label => _label.Name;
        public ImageSource? Flag => _label.Flag;
        public string? Latency
        {
            get => _latency;
            set
            {
                if (_latency == value) return;
                _latency = value;
                PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(nameof(Latency)));
            }
        }
        public string State => connected ? "Подключён" : "";

        public void UpdateSelection(bool selected)
        {
            if (Selected == selected) return;
            Selected = selected;
            PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(nameof(Selected)));
        }
    }

    private sealed record ServerGroup(VpnSubscription Subscription, string Label, ServerRow[] Servers, int Total, bool ExpandedInitially,
        string? UpdateInfo) : INotifyPropertyChanged
    {
        private bool _expanded = ExpandedInitially;
        public event PropertyChangedEventHandler? PropertyChanged;
        public string Source => Subscription.Source;
        public bool Expanded
        {
            get => _expanded;
            set
            {
                if (_expanded == value) return;
                _expanded = value;
                PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(nameof(Expanded)));
            }
        }
        public string Count => $"· {Total}";
        public bool CanRefresh => Source.Length > 0;
        public string? Website => Subscription.Website;
        public string? Announcement => Subscription.Announcement;
        public string? Details
        {
            get
            {
                string[] details = [.. new[] {
                    Subscription.UpdatedAt?.ToLocalTime().ToString("dd.MM.yyyy HH:mm"),
                    UpdateInfo,
                }.OfType<string>()];
                return details.Length > 0 ? string.Join(" · ", details) : null;
            }
        }
        public string? Traffic => Subscription.TrafficUsed is long used
            ? $"{FormatBytes(used)} / {(Subscription.TrafficLimit is > 0 ? FormatBytes(Subscription.TrafficLimit.Value) : "∞")}" : null;
        public double TrafficPercent => Subscription.TrafficUsed is long used && Subscription.TrafficLimit is > 0
            ? Math.Min(100.0, used * 100.0 / Subscription.TrafficLimit.Value) : 0;

        private static string FormatBytes(long bytes) => bytes switch
        {
            >= 1099511627776 => $"{bytes / 1099511627776d:0.#} ТБ",
            >= 1073741824 => $"{bytes / 1073741824d:0.#} ГБ",
            >= 1048576 => $"{bytes / 1048576d:0.#} МБ",
            _ => $"{bytes / 1024d:0.#} КБ",
        };
    }

    private readonly VpnRuntime _runtime = VpnRuntime.Instance;
    private readonly CancellationTokenSource _lifetime = new();
    private readonly Dictionary<string, bool> _expansion = new(StringComparer.Ordinal);
    private readonly Dictionary<string, string> _latencies = new(StringComparer.Ordinal);
    private readonly Dictionary<string, DateTimeOffset> _lastAttempt = new(StringComparer.Ordinal);
    private readonly DispatcherTimer _subscriptionTimer = new() { Interval = TimeSpan.FromMinutes(1) };
    private VpnOptions _settings = VpnOptions.Empty;
    private ServerGroup[] _groups = [];
    private bool _armed;
    private bool _busy;
    private string _connectionPhase = "";
    private bool _searchOpen;
    private CancellationTokenSource? _pingCancellation;
    private Task? _pingWork;

    public event EventHandler? StateChanged;
    public bool IsBusy => _busy || SettingsPage.IsBusy || IsRecovering;
    public bool CanToggleConnection => !_busy && !SettingsPage.IsBusy;
    public bool IsRecovering => _runtime.IsRecovering;
    public bool IsConnected => _runtime.IsConnected;
    public bool WantsConnection => IsConnected || IsRecovering;
    public bool IsArmed => _armed;
    public bool KillSwitchConfigured => _settings.UsesKillSwitch;
    public long? ConnectionLatencyMs => _runtime.ConnectionLatencyMs;
    public string ConnectionPhase => IsRecovering ? "Восстановление VPN…" : _connectionPhase;
    public bool SplitTunnelingEnabled =>
        (IsConnected ? _runtime.ConnectedAppMode ?? _settings.AppMode : _settings.AppMode) != VpnAppMode.All;
    public bool InSettings => SettingsPage.Visibility == Visibility.Visible;
    public string SettingsTitle => SettingsPage.CurrentTitle;
    public string ServiceStatus { get; private set; } = "Выключен";
    internal string MapServerLabel { get; private set; } = "не выбран";
    public string ServiceServer { get; private set; } = "не выбран";
    public string ServiceServerHint { get; private set; } = "не выбран";
    public string Notice => Feedback.Text;
    internal string ProtectionWarning => _runtime.ProtectionWarning;
    internal VpnConflictException? ConnectionConflict { get; private set; }

    public VpnServicePage() : this(null) { }

    internal VpnServicePage(VpnOptions? initialSettings)
    {
        InitializeComponent();
        SettingsPage.Lifetime = _lifetime.Token;
        SettingsPage.PageChanged += (_, _) => { if (InSettings) StateChanged?.Invoke(this, EventArgs.Empty); };
        SettingsPage.ApplyKillSwitch = ApplyKillSwitchAsync;
        SettingsPage.ReleaseKillSwitch = ReleaseKillSwitchAsync;
        _subscriptionTimer.Tick += async (_, _) => await AutoRefreshAsync();
        try { _settings = initialSettings ?? VpnSettingsStore.Load(); }
        catch (Exception ex) { Feedback.Text = ex.Message; }
        RefreshServers();
        Render(Feedback.Text);
        Loaded += async (_, _) =>
        {
            _runtime.StatusChanged += RuntimeStatus;
            _runtime.ProtectionWarningChanged += RuntimeProtectionChanged;
            _runtime.LatencyChanged += RuntimeLatencyChanged;
            _subscriptionTimer.Start();
            await RefreshProtectionAsync(Feedback.Text);
            await AutoRefreshAsync();
        };
        Unloaded += (_, _) =>
        {
            _subscriptionTimer.Stop();
            _runtime.StatusChanged -= RuntimeStatus;
            _runtime.ProtectionWarningChanged -= RuntimeProtectionChanged;
            _runtime.LatencyChanged -= RuntimeLatencyChanged;
        };
    }

    private void RefreshServers()
    {
        if (ServerGroups is null) return;
        if (!_searchOpen)
            foreach (var group in _groups) _expansion[group.Source] = group.Expanded;
        string search = Search.Text.Trim();
        var connectedServer = IsConnected ? _runtime.ConnectedServer : null;
        _groups = _settings.Subscriptions.GroupBy(item => item.Source, StringComparer.Ordinal)
            .Select(group =>
            {
                var links = group.SelectMany(item => item.Servers).Distinct(StringComparer.Ordinal).ToArray();
                var subscription = group.First();
                var label = subscription.Title ?? (Uri.TryCreate(group.Key, UriKind.Absolute, out var address) ? address.IdnHost : "Отдельные профили");
                var shown = links.Where(link => label.Contains(search, StringComparison.CurrentCultureIgnoreCase)
                    || VpnProfiles.DisplayName(link).Contains(search, StringComparison.CurrentCultureIgnoreCase))
                    .Select(link => new ServerRow(link, link == _settings.ActiveServer, link == connectedServer, group.Key.Length == 0)
                    {
                        Latency = _latencies.GetValueOrDefault(link),
                    }).ToArray();
                bool expanded = search.Length != 0 || _expansion.GetValueOrDefault(group.Key,
                    links.Contains(_settings.ActiveServer, StringComparer.Ordinal) || _expansion.Count == 0);
                var interval = _settings.AutoUpdateSubscriptions && group.Key.Length != 0
                    ? $"Автообновление: {_settings.SubscriptionUpdateHours} ч"
                    : subscription.UpdateHours is int hours ? $"Интервал провайдера: {hours} ч" : null;
                return new ServerGroup(subscription, label, shown, links.Length, expanded, interval);
            }).Where(group => group.Servers.Length != 0).ToArray();
        ServerGroups.ItemsSource = _groups;
        EmptyServers.Text = search.Length > 0 ? "Серверы не найдены." : "Добавьте подписку или ссылку VLESS, чтобы выбрать сервер.";
        EmptyServers.Visibility = _groups.Length == 0 ? Visibility.Visible : Visibility.Collapsed;
    }

    public async Task RefreshProtectionAsync(string? message = null, bool refreshServers = true)
    {
        try { _armed = await _runtime.IsKillSwitchArmedAsync(_lifetime.Token); }
        catch (OperationCanceledException) when (_lifetime.IsCancellationRequested) { return; }
        catch (Exception ex) { if (string.IsNullOrEmpty(message)) message = ex.Message; }
        if (_lifetime.IsCancellationRequested) return;
        if (refreshServers) RefreshServers();
        Render(message);
    }

    private void RuntimeStatus(string message) => Dispatcher.InvokeAsync(async () =>
    {
        if (_lifetime.IsCancellationRequested) return;
        if (_busy)
        {
            if (_connectionPhase.Length > 0) _connectionPhase = message;
            Render(message, pendingTitle: ServiceStatus);
        }
        else await RefreshProtectionAsync(message);
    });

    private void RuntimeLatencyChanged() => Dispatcher.InvokeAsync(() =>
    {
        if (IsLoaded && !_lifetime.IsCancellationRequested)
            StateChanged?.Invoke(this, EventArgs.Empty);
    });

    private void RuntimeProtectionChanged() => Dispatcher.InvokeAsync(() =>
    {
        if (IsLoaded && !_lifetime.IsCancellationRequested && !_busy) Render(preserveFeedback: true);
    });

    private void Render(string? message = null, string? pendingTitle = null, bool preserveFeedback = false)
    {
        bool connected = _runtime.IsConnected;
        var connectedServer = connected ? _runtime.ConnectedServer : null;
        var nextServer = _settings.ActiveServer;
        bool serverPending = connectedServer is not null && nextServer != connectedServer;
        var currentServer = connectedServer ?? nextServer;
        ServiceServer = ServerName(currentServer);
        MapServerLabel = currentServer.Length == 0 ? ServiceServer : VpnProfiles.DisplayName(currentServer);
        ServiceServerHint = serverPending
            ? $"Сейчас подключён: {ServiceServer}\nПосле переподключения: {ServerName(nextServer)}"
            : ServiceServer;
        UpdateServerBanner(serverPending ? ServiceServerHint : connectedServer is not null ? $"Сейчас подключён: {ServiceServer}" : "");
        string warning = ProtectionWarning;
        if (ProtectionMessage.Text != warning)
        {
            ProtectionMessage.Text = warning;
            ProtectionBanner.Visibility = warning.Length == 0 ? Visibility.Collapsed : Visibility.Visible;
            if (ProtectionBanner.IsVisible && AutomationPeer.ListenerExists(AutomationEvents.LiveRegionChanged))
                UIElementAutomationPeer.CreatePeerForElement(ProtectionMessage)?.RaiseAutomationEvent(AutomationEvents.LiveRegionChanged);
        }
        ServiceStatus = pendingTitle ?? (IsRecovering ? ConnectionPhase
            : connected && warning.Length != 0 ? "Проверьте приложения"
            : connected ? "Включён" : _armed ? "Киллсвитч активен" : "Выключен");
        SettingsPage.UpdateProtection(connected, _armed);
        if (!preserveFeedback)
        {
            Feedback.Text = !string.IsNullOrEmpty(message) ? message
                : !serverPending && _runtime.HasDeferredSettings(_settings) ? "Изменения вступят в силу при следующем подключении."
                : connected ? (_armed ? "Киллсвитч активен." : "")
                : _armed && pendingTitle is null ? "Повторите подключение или снимите блокировку в настройках." : "";
            Feedback.Visibility = Feedback.Text.Length > 0 && Feedback.Text != warning ? Visibility.Visible : Visibility.Collapsed;
        }
        AddButton.IsEnabled = ImportButton.IsEnabled = ServerGroups.IsEnabled = !_busy;
        RefreshAllButton.IsEnabled = !_busy && _settings.Subscriptions.Any(item => item.Source.Length > 0);
        StateChanged?.Invoke(this, EventArgs.Empty);
    }

    private static string ServerName(string link) =>
        link.Length == 0 ? "не выбран" : VpnServerLabel.Read(VpnProfiles.DisplayName(link)).Name;

    private void UpdateServerBanner(string message)
    {
        if (PendingServerMessage.Text == message) return;
        PendingServerMessage.Text = message;
        PendingServerMessage.ToolTip = message;
        PendingServerBanner.Visibility = message.Length == 0 ? Visibility.Collapsed : Visibility.Visible;
        if (PendingServerBanner.IsVisible && AutomationPeer.ListenerExists(AutomationEvents.LiveRegionChanged))
            UIElementAutomationPeer.CreatePeerForElement(PendingServerMessage)?.RaiseAutomationEvent(AutomationEvents.LiveRegionChanged);
    }

    private void Save(VpnOptions options)
    {
        VpnSettingsStore.Save(options);
        _settings = options;
        if (!_runtime.IsConnected) PrewarmNativeBypass();
    }

    private void PrewarmNativeBypass()
    {
        if (Window.GetWindow(this) is MainWindow { CanPrewarmNativeBypass: true })
            _ = UpdateNativeBypassAsync(true);
    }

    internal async Task<bool> UpdateNativeBypassAsync(bool enabled)
    {
        try
        {
            if (enabled) await _runtime.PrepareNativeBypassAsync(_settings, _lifetime.Token);
            else await _runtime.ReleaseNativeBypassAsync(_lifetime.Token);
            return true;
        }
        catch (OperationCanceledException) when (_lifetime.IsCancellationRequested) { return false; }
        catch (Exception ex)
        {
            string action = enabled ? "подготовить" : "освободить";
            ServiceDebugLog.Write("vpn", $"Не удалось {action} прямой маршрут: {ServiceDebugLog.Compact(ex.Message)}");
            return false;
        }
    }

    private async Task<string> ApplyKillSwitchAsync(bool enabled, CancellationToken token)
    {
        await _runtime.SetKillSwitchPreferenceAsync(enabled, token);
        Save(_settings with { KillSwitchEnabled = enabled });
        await RefreshProtectionAsync();
        var state = enabled ? "включён" : "выключен";
        if (_runtime.IsConnected)
        {
            ServiceDebugLog.Write("vpn", $"Киллсвитч {state} в настройках. Действующий сеанс сохранит текущую политику.");
            return _runtime.HasDeferredSettings(_settings) ? "Настройка применится при следующем подключении." : "";
        }
        ServiceDebugLog.Write("vpn", $"Киллсвитч {state} в настройках.");
        return "";
    }

    internal bool ReviewingDisconnect { get; private set; }

    internal async Task<bool> RequestDisconnectAsync(CancellationToken token = default)
    {
        if (ReviewingDisconnect) return false;
        ReviewingDisconnect = true;
        try
        {
            return await _runtime.DisconnectReviewedAsync((policy, items) =>
            {
                var owner = Window.GetWindow(this);
                if (owner is MainWindow main && (!main.IsVisible || main.WindowState == WindowState.Minimized))
                    main.ShowFromTray();
                var dialog = new VpnDisconnectWindow(policy, items, _settings.AppPreviews) { Owner = owner };
                return dialog.ShowDialog() == true ? dialog.Allowed : null;
            }, token);
        }
        finally { ReviewingDisconnect = false; }
    }

    private async Task<string> ReleaseKillSwitchAsync(CancellationToken token)
    {
        if (!await RequestDisconnectAsync(token)) return "Блокировка сохранена.";
        await RefreshProtectionAsync();
        return "Текущая блокировка снята.";
    }

    internal void PrewarmSettings(double width, double height)
    {
        if (SettingsPage.Visibility != Visibility.Collapsed) return;
        SettingsPage.Visibility = Visibility.Hidden;
        try { SettingsPage.Measure(new System.Windows.Size(width, height)); }
        finally { SettingsPage.Visibility = Visibility.Collapsed; }
    }

    internal void OpenSettings()
    {
        if (IsBusy || InSettings) return;
        SettingsPage.Open(_settings);
        SettingsPage.Visibility = Visibility.Visible;
        ServersPage.Visibility = Visibility.Collapsed;
        StateChanged?.Invoke(this, EventArgs.Empty);
    }

    private bool SaveSettings()
    {
        try
        {
            bool wasPending = _runtime.HasDeferredSettings(_settings);
            var updated = SettingsPage.Read(_settings);
            bool pending = _runtime.HasDeferredSettings(updated);
            Save(updated);
            if (pending && !wasPending)
                ServiceDebugLog.Write("vpn", "Настройки сохранены. VPN применит их при следующем подключении.");
            return true;
        }
        catch (Exception ex)
        {
            SettingsPage.SetFeedback(ex.Message);
            return false;
        }
    }

    private async void Settings_CloseRequested(object? sender, EventArgs e) => await CloseSettingsAsync();

    public bool CommitSettings() => !InSettings || (!SettingsPage.IsBusy && SaveSettings());

    public void ResetPage()
    {
        SettingsPage.Visibility = Visibility.Collapsed;
        ServersPage.Visibility = Visibility.Visible;
        Render(Notice);
    }

    public async Task CloseSettingsAsync()
    {
        if (!SaveSettings()) return;
        ResetPage();
        await RefreshProtectionAsync();
    }

    public async Task NavigateSettingsBackAsync()
    {
        if (!InSettings) return;
        if (!SettingsPage.TryNavigateBack()) await CloseSettingsAsync();
    }

    private void Search_Changed(object sender, TextChangedEventArgs e) => RefreshServers();

    private void ShowSearch_Click(object sender, RoutedEventArgs e)
    {
        if (_searchOpen)
        {
            SearchPanel.Visibility = Visibility.Collapsed;
            Search.Clear();
            _searchOpen = false;
            SetToolbarFields(false);
            RefreshServers();
            return;
        }
        CancelImport_Click(sender, e);
        foreach (var group in _groups) _expansion[group.Source] = group.Expanded;
        _searchOpen = true;
        SetToolbarFields(true);
        Reveal(SearchPanel, Search);
    }

    private void ShowImport_Click(object sender, RoutedEventArgs e)
    {
        if (ImportPanel.Visibility == Visibility.Visible) CancelImport_Click(sender, e);
        else ShowImport();
    }

    public void ShowImport()
    {
        if (_searchOpen) ShowSearch_Click(this, new RoutedEventArgs());
        SetToolbarFields(true);
        Reveal(ImportPanel, Source);
    }

    private static void Reveal(FrameworkElement panel, System.Windows.Controls.TextBox input)
    {
        panel.Visibility = Visibility.Visible;
        panel.BeginAnimation(OpacityProperty, new DoubleAnimation(0, 1, TimeSpan.FromMilliseconds(150)));
        var transform = new TranslateTransform();
        panel.RenderTransform = transform;
        transform.BeginAnimation(TranslateTransform.XProperty,
            new DoubleAnimation(36, 0, TimeSpan.FromMilliseconds(180)) { EasingFunction = new QuadraticEase() });
        input.Focus();
    }

    private void SetToolbarFields(bool visible)
    {
        var fill = new GridLength(1, GridUnitType.Star);
        Toolbar.ColumnDefinitions[0].Width = visible ? new GridLength(0) : fill;
        Toolbar.ColumnDefinitions[2].Width = visible ? fill : new GridLength(0);
    }

    private void SearchInput_KeyDown(object sender, System.Windows.Input.KeyEventArgs e)
    {
        if (e.Key != System.Windows.Input.Key.Escape) return;
        ShowSearch_Click(sender, e);
        SearchButton.Focus();
        e.Handled = true;
    }

    private void Source_KeyDown(object sender, System.Windows.Input.KeyEventArgs e)
    {
        if (e.Key == System.Windows.Input.Key.Enter) Import_Click(sender, e);
        else if (e.Key == System.Windows.Input.Key.Escape) CancelImport_Click(sender, e);
        else return;
        e.Handled = true;
    }

    private void CancelImport_Click(object sender, RoutedEventArgs e)
    {
        Source.Clear();
        ImportPanel.Visibility = Visibility.Collapsed;
        if (!_searchOpen) SetToolbarFields(false);
    }

    private async void RefreshAll_Click(object sender, RoutedEventArgs e) =>
        await RunServerActionAsync("Обновление подписок…", RefreshAllAsync);

    private void GroupSummary_MouseLeftButtonUp(object sender, MouseButtonEventArgs e)
    {
        if (e.Handled || sender is not FrameworkElement { Tag: ToggleButton toggle }) return;

        for (var node = e.OriginalSource as DependencyObject; node is not null && node != sender;)
        {
            if (node is ButtonBase) return;
            node = node switch
            {
                Visual visual => VisualTreeHelper.GetParent(visual),
                ContentElement content => ContentOperations.GetParent(content) ?? LogicalTreeHelper.GetParent(content),
                _ => LogicalTreeHelper.GetParent(node),
            };
        }

        toggle.SetCurrentValue(ToggleButton.IsCheckedProperty, toggle.IsChecked != true);
        e.Handled = true;
    }

    private async void RemoveGroup_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not MenuItem { Parent: ContextMenu { PlacementTarget: FrameworkElement { DataContext: ServerGroup { CanRefresh: true } group } } }) return;
        await RunServerActionAsync("Удаление подписки…", _ =>
        {
            var subscriptions = _settings.Subscriptions.Where(item => item.Source != group.Source).ToArray();
            var active = subscriptions.Any(item => item.Servers.Contains(_settings.ActiveServer, StringComparer.Ordinal))
                ? _settings.ActiveServer : subscriptions.FirstOrDefault()?.Servers.FirstOrDefault() ?? "";
            Save(_settings with { Subscriptions = subscriptions, ActiveServer = active });
            _expansion.Remove(group.Source);
            _lastAttempt.Remove(group.Source);
            foreach (var row in group.Servers) _latencies.Remove(row.Link);
            return Task.FromResult("Подписка удалена.");
        });
    }

    private void OpenWebsite_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not FrameworkElement { Tag: ServerGroup { Website: { } website } } ||
            !Uri.TryCreate(website, UriKind.Absolute, out var address) || address.Scheme is not ("http" or "https")) return;
        try { Process.Start(new ProcessStartInfo(address.AbsoluteUri) { UseShellExecute = true }); }
        catch (Exception) { Render("Не удалось открыть сайт подписки."); }
    }

    private async void PingGroup_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not FrameworkElement { Tag: ServerGroup group }) return;
        if (IsBusy || _pingCancellation is not null) return;
        _expansion[group.Source] = true;
        group.Expanded = true;
        await StartPingAsync(_settings.Subscriptions.Where(item => item.Source == group.Source)
            .SelectMany(item => item.Servers).Distinct(StringComparer.Ordinal).ToArray());
    }

    private async void PingServer_Click(object sender, RoutedEventArgs e)
    {
        if (sender is MenuItem { Parent: ContextMenu { PlacementTarget: FrameworkElement { Tag: ServerRow row } } })
            await StartPingAsync([row.Link]);
    }

    private async Task StartPingAsync(string[] links)
    {
        if (links.Length == 0 || IsBusy || _pingCancellation is not null) return;
        using var cancellation = CancellationTokenSource.CreateLinkedTokenSource(_lifetime.Token);
        _pingCancellation = cancellation;
        string? message = null;
        try
        {
            var work = PingServersAsync(links, cancellation.Token);
            _pingWork = work;
            message = await work;
        }
        catch (OperationCanceledException) when (cancellation.IsCancellationRequested) { }
        catch (Exception ex) { message = ex.Message; }
        finally
        {
            _pingWork = null;
            _pingCancellation = null;
            if (message is not null && !IsBusy) Render(message);
        }
    }

    private async Task<string> PingServersAsync(string[] links, CancellationToken token)
    {
        const int maxConcurrent = 6;
        string corePath = _runtime.ProbeCorePath;
        if (!File.Exists(corePath)) return "Ядро Xray не найдено.";
        bool connected = _runtime.IsConnected;
        string? uplink = connected ? _runtime.FindConnectedProbeUplink() : null;
        if (connected && uplink is null) return "Не найден внешний сетевой интерфейс для проверки в обход VPN.";
        bool armed = await _runtime.IsKillSwitchArmedAsync(token);
        VpnDnsProvider? resolver = armed || connected ? _settings.DnsProvider : null;

        int next = 0;
        int completed = 0;
        int available = 0;
        ShowProgress();
        await Task.WhenAll(Enumerable.Range(0, Math.Min(maxConcurrent, links.Length)).Select(_ => MeasureAsync()));
        if (available == 0 && armed && !connected)
            return "Серверы не ответили. После обрыва активен киллсвитч. Снимите блокировку в настройках VPN для повторной проверки.";
        return uplink is null ? $"Ответили через прокси: {available} из {links.Length}."
            : $"Ответили в обход текущего VPN: {available} из {links.Length}.";

        async Task MeasureAsync()
        {
            while (next < links.Length)
            {
                token.ThrowIfCancellationRequested();
                string link = links[next++];
                SetLatency(link, "проверяю…");
                try
                {
                    var latency = await VpnProxyProbe.MeasureAsync(corePath, link, resolver, uplink, token);
                    token.ThrowIfCancellationRequested();
                    _latencies[link] = latency is long milliseconds ? $"{milliseconds} мс" : "нет ответа";
                    if (latency.HasValue) available++;
                    completed++;
                    ShowProgress();
                }
                finally { SetLatency(link, _latencies.GetValueOrDefault(link)); }
            }
        }

        void SetLatency(string link, string? value)
        {
            foreach (var row in _groups.SelectMany(group => group.Servers).Where(row => row.Link == link))
                row.Latency = value;
        }

        void ShowProgress()
        {
            if (IsBusy || token.IsCancellationRequested) return;
            Feedback.Visibility = Visibility.Visible;
            Feedback.Text = $"Проверено {completed} из {links.Length} · ответили {available}";
        }
    }

    private async Task CancelPingAsync()
    {
        var cancellation = _pingCancellation;
        var work = _pingWork;
        if (cancellation is null) return;
        cancellation.Cancel();
        if (work is null) return;
        try { await work; }
        catch (Exception) when (cancellation.IsCancellationRequested) { }
    }

    private async Task AutoRefreshAsync()
    {
        if (IsBusy || _pingCancellation is not null || InSettings || !_settings.AutoUpdateSubscriptions) return;
        var now = DateTimeOffset.UtcNow;
        var interval = TimeSpan.FromHours(Math.Clamp(_settings.SubscriptionUpdateHours, 1, 12));
        var due = _settings.Subscriptions.Where(item => item.Source.Length > 0 &&
            now - (item.UpdatedAt ?? DateTimeOffset.MinValue) >= interval &&
            now - _lastAttempt.GetValueOrDefault(item.Source) >= TimeSpan.FromMinutes(15))
            .Select(item => item.Source).Distinct(StringComparer.Ordinal).ToArray();
        if (due.Length == 0) return;
        await RunServerActionAsync("Обновление подписок…", token => RefreshAsync(due, token));
    }

    private void Server_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not System.Windows.Controls.Button { Tag: ServerRow row } || _settings.ActiveServer == row.Link) return;
        try
        {
            Save(_settings with { ActiveServer = row.Link });
            foreach (var server in _groups.SelectMany(group => group.Servers))
                server.UpdateSelection(server.Link == row.Link);
            Render(preserveFeedback: true);
        }
        catch (Exception ex) { Render(ex.Message); }
    }

    private async void RemoveServer_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not MenuItem { Parent: ContextMenu { PlacementTarget: FrameworkElement { Tag: ServerRow { IsStandalone: true } row } } }) return;
        await RunServerActionAsync("Удаление VLESS-ссылки…", _ =>
        {
            var subscriptions = _settings.Subscriptions.Select(item => item.Source.Length == 0
                    ? item with { Servers = item.Servers.Where(link => link != row.Link).ToArray() } : item)
                .Where(item => item.Servers.Length != 0).ToArray();
            var active = subscriptions.Any(item => item.Servers.Contains(_settings.ActiveServer, StringComparer.Ordinal))
                ? _settings.ActiveServer : subscriptions.FirstOrDefault()?.Servers[0] ?? "";
            Save(_settings with { Subscriptions = subscriptions, ActiveServer = active });
            if (_settings.Subscriptions.All(item => !item.Servers.Contains(row.Link, StringComparer.Ordinal)))
                _latencies.Remove(row.Link);
            return Task.FromResult("VLESS-ссылка удалена.");
        });
    }

    private async void Import_Click(object sender, RoutedEventArgs e)
    {
        await RunServerActionAsync("Загрузка подписки…", async token =>
        {
            string value = Source.Text.Trim();
            var imported = value.StartsWith("vless://", StringComparison.OrdinalIgnoreCase)
                ? VpnProfiles.ParseSubscription("", value) : await VpnProfiles.FetchAsync(value, token);
            var subscriptions = _settings.Subscriptions.Where(item =>
                imported.Source.Length == 0 ? !item.Servers.SequenceEqual(imported.Servers) : item.Source != imported.Source);
            Save(_settings with { Subscriptions = [.. subscriptions, imported], ActiveServer = imported.Servers[0] });
            foreach (var group in _groups.Where(group => group.Source == imported.Source)) group.Expanded = true;
            _expansion[imported.Source] = true;
            Search.Clear();
            CancelImport_Click(sender, e);
            return $"Добавлено серверов: {imported.Servers.Length}.";
        });
    }

    private async void RefreshGroup_Click(object sender, RoutedEventArgs e)
    {
        if (sender is System.Windows.Controls.Button { Tag: ServerGroup group })
            await RunServerActionAsync("Обновление подписки…", token => RefreshAsync([group.Source], token));
    }

    private Task<string> RefreshAllAsync(CancellationToken token) => RefreshAsync(
        _settings.Subscriptions.Select(item => item.Source).Where(source => source.Length != 0).Distinct(StringComparer.Ordinal), token);

    private async Task<string> RefreshAsync(IEnumerable<string> sources, CancellationToken token)
    {
        var updates = new Dictionary<string, VpnSubscription>(StringComparer.Ordinal);
        var errors = new List<string>();
        foreach (var source in sources)
        {
            _lastAttempt[source] = DateTimeOffset.UtcNow;
            try { updates[source] = await VpnProfiles.FetchAsync(source, token); }
            catch (Exception ex) when (ex is not OperationCanceledException) { errors.Add(ex.Message); }
        }
        if (updates.Count == 0) return errors.FirstOrDefault() ?? "Добавьте подписку, чтобы обновить серверы.";
        string active = _settings.ActiveServer;
        var previousGroup = _settings.Subscriptions.FirstOrDefault(item => item.Servers.Contains(active, StringComparer.Ordinal));
        if (previousGroup is not null && updates.TryGetValue(previousGroup.Source, out var updated) &&
            !updated.Servers.Contains(active, StringComparer.Ordinal))
        {
            var previousName = VpnProfiles.DisplayName(active);
            active = updated.Servers.FirstOrDefault(link => VpnProfiles.DisplayName(link) == previousName) ?? updated.Servers[0];
        }
        Save(_settings with { Subscriptions = _settings.Subscriptions.Select(item => updates.GetValueOrDefault(item.Source, item)).ToArray(), ActiveServer = active });
        if (InSettings) SettingsPage.ApplySubscription(_settings);
        return errors.Count == 0 ? $"Обновлено подписок: {updates.Count}." : $"Обновлено: {updates.Count}. С ошибкой: {errors.Count}. {errors[0]}";
    }

    private async Task RunServerActionAsync(string title, Func<CancellationToken, Task<string>> action,
        bool refreshServers = true, bool allowDuringRecovery = false)
    {
        if (!CanToggleConnection || IsRecovering && !allowDuringRecovery) return;
        _busy = true;
        Render(pendingTitle: title);
        string? message = null;
        ConnectionConflict = null;
        try
        {
            await CancelPingAsync();
            message = await action(_lifetime.Token);
        }
        catch (VpnConflictException ex) { ConnectionConflict = ex; message = ex.Message; }
        catch (OperationCanceledException) { message = "Истекло время ожидания. Попробуйте ещё раз."; }
        catch (HttpRequestException) { message = "Не удалось связаться с сервером."; }
        catch (Exception ex) { message = ex.Message; }
        finally
        {
            if (!string.IsNullOrEmpty(message)) ServiceDebugLog.Write("vpn", $"{title} {ServiceDebugLog.Compact(message)}");
            _busy = false;
            _connectionPhase = "";
            await RefreshProtectionAsync(message, refreshServers);
        }
    }

    public bool NeedsServer => !WantsConnection && _settings.ActiveServer.Length == 0;

    public async Task<bool> ToggleConnectionAsync()
    {
        if (!CanToggleConnection || NeedsServer) return false;
        bool cancelled = false;
        bool disconnect = WantsConnection;
        // The tray can start a session while the application list is still open.
        if (!disconnect && !CommitSettings()) return false;
        _connectionPhase = disconnect ? "Отключение…" : "Подключение…";
        await RunServerActionAsync(_connectionPhase, async token =>
        {
            if (disconnect) cancelled = !await RequestDisconnectAsync(token);
            else await _runtime.ConnectAsync(_settings, token);
            return "";
        }, allowDuringRecovery: disconnect);
        return !cancelled;
    }

    public async Task StartOnWindowsLaunchAsync()
    {
        if (_runtime.IsConnected || NeedsServer) return;
        await RunServerActionAsync("Автозапуск VPN…", async token =>
        {
            await _runtime.ConnectAsync(_settings, token);
            return "VPN подключён автоматически.";
        });
    }

    public async Task<bool> DisableComponentAsync()
    {
        bool cancelled = false;
        await RunServerActionAsync("Отключение VPN…", async token =>
        {
            cancelled = !await RequestDisconnectAsync(token);
            return cancelled ? "" : "Компонент VPN отключён.";
        });
        return !cancelled;
    }
}
