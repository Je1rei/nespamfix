using System.Diagnostics;
using System.Net;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Threading;
using NetFix.Services;
using NetFix.Services.Vpn;
using NetFix.Models;
using NetFix.Controls;
using Point = System.Windows.Point;
using Button = System.Windows.Controls.Button;
using Country = NetFix.Services.HomeCountryIndex.Country;

namespace NetFix;

public partial class MainWindow
{
    private sealed record MapGroup(Country Country, int Count, string Details, int Direct = 0, int Vpn = 0, int Unknown = 0, bool DirectMoving = false, bool VpnMoving = false, bool UnknownMoving = false);
    private sealed record MapSample(MapGroup[] Groups, Country? Server);
    private Country? _mapServer;
    private string? _mapLabel;
    private string? _profileCountry;
    private Country? _peerCountry;

    private void UpdateMapServerLabel(string label)
    {
        if (_mapLabel == label) return;
        _mapLabel = label;
        var display = Views.VpnServerLabel.ForMap(label);
        MapServerName.Text = display.Name;
        _profileCountry = display.Code;
        _peerCountry = null;
        UpdateMapFlag();
    }

    private void UpdateMapFlag()
    {
        var code = _profileCountry ?? _peerCountry?.Code;
        MapServerFlag.Source = code == null ? null : Views.VpnServerLabel.Read(code).Flag;
        MapServerFlag.Visibility = MapServerFlag.Source == null ? Visibility.Collapsed : Visibility.Visible;
    }
    private readonly HomeTrafficTracker _mapTraffic = new();
    private readonly HomeRelayTracker _mapRelay = new();
    private int _mapSampleNumber;
    private readonly DispatcherTimer _mapTimer = new(DispatcherPriority.Background);
    private bool _mapBusy;
    private int _mapGeneration;
    private MapGroup[] _groupsOnMap = [];
    private string? _selectedCountry;
    private bool _mapInitialized;

    private void InitHomeMap()
    {
        _manualLocation = HomeLocation.LoadManual();
        CityChoice.ItemsSource = HomeLocation.Cities.OrderBy(city => city.City).ToArray();
        ApplyOrigin(_manualLocation ?? HomeLocation.Default);
        _mapInitialized = true;
        _mapTimer.Tick += async (_, _) => await SampleHomeMapAsync();
        TrafficHome.IsVisibleChanged += (_, _) => { UpdateMapActivity(); UpdateMapInfoVisibility(); };
        OnboardLayer.IsVisibleChanged += (_, _) => UpdateMapActivity();
        Closed += (_, _) => { _mapInitialized = false; _mapTimer.Stop(); _mapInfoHideTimer?.Stop(); _mapGeneration++; };
        UpdateMapActivity();
        if (_manualLocation == null) _ = LocateComputerAsync();
    }

    private void UpdateMapActivity()
    {
        UpdateMapHoliday();
        if (!_mapInitialized) return;
        bool active = TrafficHome.IsVisible && !IsWindowIdle && !HomeCovered && !OnboardLayer.IsVisible;
        MapParticles.SetActive(active && !_settings.MaxPerformance && SystemParameters.ClientAreaAnimation);
        _mapTimer.Interval = TimeSpan.FromSeconds(_settings.MaxPerformance ? 12 : 3);
        if (_mapTimer.IsEnabled == active) return;
        _mapGeneration++;
        if (!active) { _mapTimer.Stop(); UpdateMapParticles([]); return; }
        _mapTimer.Start();
        _ = SampleHomeMapAsync();
    }

    private MapSample ReadHomeMap() => ReadHomeMap(_mapGeneration, !_settings.MaxPerformance);

    private MapSample ReadHomeMap(int generation, bool measureTraffic)
    {
        var index = HomeCountryIndex.Shared.Value;
        var runtime = VpnRuntime.Instance;
        var observed = runtime.ReadObservedRoutes();
        var adapters = ConnectionAnalysisService.GetAdaptersList();
        var core = runtime.ActiveCorePid;
        int relayPort = runtime.MapRelayPort;
        var sockets = ConnectionAnalysisService.HomeTcpConnections(measureTraffic, relayPort, core ?? 0, _mapSampleNumber++);
        var moving = _mapTraffic.Update(sockets, generation);
        var server = runtime.FindMapServer(sockets);

        var processNames = new Dictionary<int, (string Name, string Path)>();
        var grouped = new Dictionary<Country, List<(string Description, VpnEgress Exit, bool Moving)>>();
        foreach (var socket in sockets)
        {
            if (socket.State != "ESTABLISHED" || socket.ProcessId == core ||
                !IPAddress.TryParse(socket.RemoteAddress, out var address) || index.Lookup(address) is not { } country) continue;
            if (!processNames.TryGetValue(socket.ProcessId, out var owner))
            {
                owner = ("", "");
                try
                {
                    using var process = Process.GetProcessById(socket.ProcessId);
                    owner.Name = process.ProcessName;
                    if (runtime.IsConnected)
                    {
                        try { owner.Path = process.MainModule?.FileName ?? ""; }
                        catch (Exception ex) when (ex is InvalidOperationException or System.ComponentModel.Win32Exception) { }
                    }
                }
                catch (Exception ex) when (ex is ArgumentException or InvalidOperationException or System.ComponentModel.Win32Exception) { }
                processNames[socket.ProcessId] = owner;
            }
            var exit = ConnectionAnalysisService.HomeSocketEgress(socket, adapters, observed, owner.Path, owner.Name);
            if (exit == VpnEgress.Block) continue;
            if (!grouped.TryGetValue(country, out var list)) grouped[country] = list = [];
            string name = string.IsNullOrEmpty(owner.Name) ? $"PID {socket.ProcessId}" : owner.Name;
            list.Add(($"{name} · {socket.RemoteAddress} · {RouteLabel(exit)}", exit, moving.Contains(socket)));
        }
        foreach (var route in _mapRelay.Read(sockets, observed, core ?? 0, relayPort, generation))
        {
            if (index.Lookup(route.Target.Address) is not { } country) continue;
            if (!grouped.TryGetValue(country, out var list)) grouped[country] = list = [];
            list.Add(($"Xray SOCKS · {route.Target.Address} · {RouteLabel(route.Exit)}",
                route.Exit, moving.Contains(route.Socket)));
        }
        var groups = grouped.OrderByDescending(g => g.Value.Count).ThenBy(g => g.Key.Code)
            .Select(g => new MapGroup(g.Key, g.Value.Count,
                string.Join("\n", g.Value.Select(item => item.Description).Distinct().Take(5)),
                g.Value.Count(item => item.Exit == VpnEgress.Direct),
                g.Value.Count(item => item.Exit == VpnEgress.Proxy),
                g.Value.Count(item => item.Exit != VpnEgress.Direct && item.Exit != VpnEgress.Proxy),
                g.Value.Any(item => item.Exit == VpnEgress.Direct && item.Moving),
                g.Value.Any(item => item.Exit == VpnEgress.Proxy && item.Moving),
                g.Value.Any(item => item.Exit != VpnEgress.Direct && item.Exit != VpnEgress.Proxy && item.Moving))).ToArray();
        if (core != runtime.ActiveCorePid) return new([], null);
        return new(groups, server == null ? null : index.Lookup(server));
    }

    private static string RouteLabel(VpnEgress exit) => exit switch
    {
        VpnEgress.Direct => "Напрямую",
        VpnEgress.Proxy => "VPN",
        _ => "Не подтверждён"
    };
    private async Task SampleHomeMapAsync()
    {
        if (_mapBusy || !_mapTimer.IsEnabled) return;
        int generation = _mapGeneration;
        _mapBusy = true;
        try
        {
            bool measureTraffic = !_settings.MaxPerformance;
            var sample = await Task.Run(() => ReadHomeMap(generation, measureTraffic));
            if (generation != _mapGeneration) return;
            var server = sample.Server;
            if (server != null && _profileCountry != null)
                server = HomeCountryIndex.Shared.Value.ByCode(_profileCountry) ?? server;
            bool changedServer = _mapServer != server || _peerCountry != sample.Server;
            _mapServer = server;
            _peerCountry = sample.Server;
            if (changedServer) UpdateMapFlag();
            ShowMap(sample.Groups, changedServer);
        }
        catch (Exception ex) when (ex is System.IO.IOException or System.ComponentModel.Win32Exception or System.IO.InvalidDataException)
        {
            if (generation != _mapGeneration) return;
            UpdateMapParticles([]);
            _groupsOnMap = _groupsOnMap.Select(group => group with
                { DirectMoving = false, VpnMoving = false, UnknownMoving = false }).ToArray();
            MapSummary.Text = "Не удалось обновить карту";
        }
        finally
        {
            _mapBusy = false;
            if (generation != _mapGeneration && _mapTimer.IsEnabled) _ = SampleHomeMapAsync();
        }
    }

    private static Geometry MapLand()
    {
        var dots = new StreamGeometry();
        using (var ctx = dots.Open())
        {
            for (int row = 0; row < 74; row++)
            for (int col = 0; col < 180; col++)
            {
                if (!GlobeLandMask.IsLand(89 - 2 * row, -179 + 2 * col)) continue;
                double x = 14 + col * 4.3, y = 10 + row * 4;
                ctx.BeginFigure(new Point(x - 1.3, y), true, true);
                ctx.ArcTo(new Point(x + 1.3, y), new System.Windows.Size(1.3, 1.3), 0, false, SweepDirection.Clockwise, true, false);
                ctx.ArcTo(new Point(x - 1.3, y), new System.Windows.Size(1.3, 1.3), 0, false, SweepDirection.Clockwise, true, false);
            }
        }
        dots.Freeze();
        return dots;
    }

    private void ShowMap(MapGroup[] groups, bool force = false)
    {
        if (MapDots.Source == null && TrafficHome.Visibility == Visibility.Visible)
        {
            var visual = new DrawingVisual();
            using (var context = visual.RenderOpen())
                context.DrawGeometry((System.Windows.Media.Brush)FindResource("BrushTextSecondary"), null, MapLand());
            var bitmap = new System.Windows.Media.Imaging.RenderTargetBitmap(1200, 501, 144, 144, PixelFormats.Pbgra32);
            bitmap.Render(visual);
            bitmap.Freeze();
            MapDots.Source = bitmap;
        }
        if (!force && groups.Length > 0 && _groupsOnMap.SequenceEqual(groups)) return;
        bool sameMarkers = !force && groups.Length > 0 && _groupsOnMap.Length == groups.Length &&
            groups.Select(g => (g.Country.Code, g.Direct > 0, g.Vpn > 0, g.Unknown > 0)).ToHashSet()
                .SetEquals(_groupsOnMap.Select(g => (g.Country.Code, g.Direct > 0, g.Vpn > 0, g.Unknown > 0)));
        bool changedMotion = !groups.Select(g => (g.Country.Code, g.DirectMoving, g.VpnMoving, g.UnknownMoving)).ToHashSet()
            .SetEquals(_groupsOnMap.Select(g => (g.Country.Code, g.DirectMoving, g.VpnMoving, g.UnknownMoving)));
        _groupsOnMap = groups;
        if (sameMarkers)
        {
            var current = groups.ToDictionary(g => g.Country.Code);
            foreach (Button pin in MapPins.Children)
                UpdateMapPin(pin, current[(string)pin.Tag]);
            if (changedMotion) UpdateMapParticles(groups);
            ShowMapSummary();
            return;
        }
        MapPins.Children.Clear();
        Point? server = _mapServer is { } country ? MapPoint(country) : null;
        MapArcs.Data = BuildMapLines(groups.Where(g => g.Direct > 0).Select(g => MapPoint(g.Country)), _mapOrigin);
        MapUnknownArcs.Data = BuildMapLines(groups.Where(g => g.Unknown > 0).Select(g => MapPoint(g.Country)), _mapOrigin);
        var vpnTargets = groups.Where(g => g.Vpn > 0).Select(g => MapPoint(g.Country)).ToArray();
        MapVpnArcs.Data = BuildMapLines(vpnTargets, server);
        MapVpnLink.Data = BuildMapLines(server.HasValue ? [server.Value] : [], _mapOrigin);
        UpdateMapParticles(groups);
        MapServer.Visibility = server.HasValue ? Visibility.Visible : Visibility.Collapsed;
        if (server is Point peer)
        {
            Canvas.SetLeft(MapServer, peer.X - 10);
            Canvas.SetTop(MapServer, peer.Y - 10);
            MapServer.ToolTip = _peerCountry != null && _peerCountry != _mapServer
                ? $"По профилю: {_mapServer!.Name}\nВходной узел по IP: {_peerCountry.Name}"
                : $"VPN-сервер · {_mapServer!.Name}";
        }
        foreach (var group in groups.Reverse())
        {
            Point point = MapPoint(group.Country);
            var pin = new Button
            {
                Tag = group.Country.Code, Style = (Style)TrafficHome.FindResource("MapPinStyle"),
                Foreground = group.Vpn > 0 && group.Direct == 0 ? MapVpnArcs.Stroke :
                    group.Direct > 0 ? MapArcs.Stroke : MapUnknownArcs.Stroke
            };
            UpdateMapPin(pin, group);
            pin.Click += SelectMapCountry;
            Canvas.SetLeft(pin, point.X - 10);
            Canvas.SetTop(pin, point.Y - 10);
            MapPins.Children.Add(pin);
        }        MapOrigin.Visibility = _mapOrigin.HasValue ? Visibility.Visible : Visibility.Collapsed;
        ShowMapSummary();
    }

    private void UpdateMapParticles(MapGroup[] groups)
    {
        Point? server = _mapServer is { } country ? MapPoint(country) : null;
        bool vpnMoving = server.HasValue && groups.Any(g => g.VpnMoving);
        MapParticles.SetRoutes(
            (BuildMapLines(vpnMoving ? [server!.Value] : [], _mapOrigin), MapVpnLink.Stroke),
            (BuildMapLines(groups.Where(g => g.VpnMoving).Select(g => MapPoint(g.Country)), server), MapVpnArcs.Stroke),
            (BuildMapLines(groups.Where(g => g.DirectMoving).Select(g => MapPoint(g.Country)), _mapOrigin), MapArcs.Stroke),
            (BuildMapLines(groups.Where(g => g.UnknownMoving).Select(g => MapPoint(g.Country)), _mapOrigin), MapUnknownArcs.Stroke));
    }

    private static Point MapPoint(Country country) =>
        new(14 + (country.Longitude + 179) * 2.15, 10 + (89 - country.Latitude) * 2);

    private static Geometry BuildMapLines(IEnumerable<Point> targets, Point? origin)
    {
        var geometry = new StreamGeometry();
        using (var ctx = geometry.Open())
        {
            if (origin is Point start)
                foreach (var end in targets)
                {
                    if ((start - end).Length < .2) continue;
                    double rise = Math.Clamp(Math.Abs(end.X - start.X) * .28, 12, 95);
                    ctx.BeginFigure(start, false, false);
                    ctx.QuadraticBezierTo(new Point((start.X + end.X) / 2, Math.Max(0, Math.Min(start.Y, end.Y) - rise)), end, true, false);
                }
        }
        geometry.Freeze();
        return geometry;
    }
    private static void UpdateMapPin(Button pin, MapGroup group)
    {
        pin.ToolTip = $"{group.Country.Name} · Напрямую: {group.Direct} · VPN: {group.Vpn} · Не подтверждено: {group.Unknown}\n{group.Details}";
        System.Windows.Automation.AutomationProperties.SetName(pin, $"{group.Country.Name}, TCP: {group.Count}");
    }

    private void SelectMapCountry(object sender, RoutedEventArgs e)
    {
        var code = (string)((Button)sender).Tag;
        _selectedCountry = _selectedCountry == code ? null : code;
        ShowMapSummary();
    }

    private void ShowMapSummary()
    {
        if (_placingLocation)
        {
            MapSummary.Text = "Нажмите на карте там, где находится этот ПК";
            return;
        }
        var selected = _groupsOnMap.FirstOrDefault(g => g.Country.Code == _selectedCountry);
        if (selected == null) _selectedCountry = null;
        MapSummary.Text = selected != null
            ? $"{selected.Country.Name} · TCP: {selected.Count} · {selected.Details.Split('\n')[0]}"
            : string.Empty;
        MapSummary.ToolTip = selected?.Details;
    }

    private void HomeLayout_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not Button choice) return;
        HideSegmentHover(choice);
        _settings.ClassicHomeLayout = choice == ClassicLayoutChoice;
        SettingsService.Save(_settings);
        ApplyHomeLayout();
        UpdateHomeBackgroundPause();
    }

    private void ApplyHomeLayout()
    {
        bool map = !_settings.ClassicHomeLayout;
        MoveSegmentThumb(HomeLayoutThumb, HomeLayoutShift, map ? 1 : 0);
        ClassicHomeOptions.Visibility = map ? Visibility.Collapsed : Visibility.Visible;
        LocationOptions.Visibility = map ? Visibility.Visible : Visibility.Collapsed;
        ClassicHome.Visibility = map ? Visibility.Collapsed : Visibility.Visible;
        TrafficHome.Visibility = map ? Visibility.Visible : Visibility.Collapsed;
        if (!map && _placingLocation) SetPlacement(false);
        GlobeHost.Visibility = map || _settings.MaxPerformance ? Visibility.Collapsed : Visibility.Visible;
        if (!map) Dispatcher.BeginInvoke(UpdateGlobePlacement, DispatcherPriority.Loaded);
    }

    private HomeLocation.Position? _manualLocation;
    private Point? _mapOrigin;
    private int _locationVersion;
    private bool _placingLocation;
    private bool _mapInfoShown;
    private DispatcherTimer? _mapInfoHideTimer;

    private async Task LocateComputerAsync()
    {
        if (_manualLocation != null || !_mapInitialized) return;
        int version = ++_locationVersion;
        LocationStatus.Text = "Определяю положение через Windows…";
        var point = await Task.Run(HomeLocation.ReadWindows);
        if (!_mapInitialized || version != _locationVersion) return;
        ApplyOrigin(point ?? HomeLocation.Default);
    }
    private void ApplyOrigin(HomeLocation.Position? location)
    {
        _mapOrigin = null;
        if (location is { Valid: true } p)
        {
            double x = 14 + (p.Longitude + 179) * 2.15;
            double y = 10 + (89 - p.Latitude) * 2;
            _mapOrigin = new Point(x, Math.Min(326, y));
            Canvas.SetLeft(PcMarker, x - 7.5);
            Canvas.SetTop(PcMarker, _mapOrigin.Value.Y - 7.5);
        }
        LocationStatus.Text = _manualLocation is { } manual
            ? manual.City ?? "Точка указана вручную"
            : location == HomeLocation.Default ? "Москва (по умолчанию)" : "Положение Windows";
        CityChoice.SelectedItem = HomeLocation.Cities.Where(city => city == location).Select(city => (object)city).FirstOrDefault();
        SetPlacement(_placingLocation);
        ShowMap(_groupsOnMap, force: true);
    }

    private void MapInfoMouseChanged(object sender, System.Windows.Input.MouseEventArgs e)
    {
        Dispatcher.BeginInvoke(UpdateMapInfoVisibility, DispatcherPriority.Input);
    }

    private bool WantsMapInfo => TrafficHome.IsVisible &&
        (_placingLocation || !_mapOrigin.HasValue || MainPageContainer.IsMouseOver);

    private void UpdateMapInfoVisibility()
    {
        if (WantsMapInfo)
        {
            _mapInfoHideTimer?.Stop();
            SetMapInfoVisible(true);
        }
        else if (!TrafficHome.IsVisible)
        {
            _mapInfoHideTimer?.Stop();
            SetMapInfoVisible(false);
        }
        else if (_mapInfoShown && _mapInfoHideTimer?.IsEnabled != true)
        {
            if (_mapInfoHideTimer == null)
            {
                _mapInfoHideTimer = new DispatcherTimer(DispatcherPriority.Background)
                {
                    Interval = TimeSpan.FromMilliseconds(450)
                };
                _mapInfoHideTimer.Tick += (_, _) =>
                {
                    _mapInfoHideTimer.Stop();
                    if (!WantsMapInfo) SetMapInfoVisible(false);
                };
            }
            _mapInfoHideTimer.Start();
        }
    }
    private void SetMapInfoVisible(bool visible)
    {
        if (_mapInfoShown == visible) return;
        _mapInfoShown = visible;
        AnimateMapInfoBar(MapInfoBar, MapInfoShift, visible, 34);
        AnimateMapInfoBar(MapVpnInfoBar, MapVpnInfoShift, visible, -24);
    }

    private void AnimateMapInfoBar(FrameworkElement bar, TranslateTransform shift, bool visible, double hiddenY)
    {
        double y = shift.Y;
        double opacity = bar.Opacity;
        shift.BeginAnimation(TranslateTransform.YProperty, null);
        bar.BeginAnimation(OpacityProperty, null);
        shift.Y = visible ? 0 : hiddenY;
        bar.Opacity = visible ? 1 : 0;
        bar.IsHitTestVisible = visible;
        if (!SystemParameters.ClientAreaAnimation || _settings.MaxPerformance) return;
        var duration = TimeSpan.FromMilliseconds(visible ? 190 : 130);
        shift.BeginAnimation(TranslateTransform.YProperty,
            new DoubleAnimation(y, shift.Y, duration)
            {
                EasingFunction = new QuadraticEase { EasingMode = EasingMode.EaseOut },
                FillBehavior = FillBehavior.Stop
            });
        bar.BeginAnimation(OpacityProperty,
            new DoubleAnimation(opacity, bar.Opacity, duration) { FillBehavior = FillBehavior.Stop });
    }
    private void SetPlacement(bool placing)
    {
        _placingLocation = placing;
        MapSurface.Cursor = placing ? System.Windows.Input.Cursors.Cross : null;
        PickOrigin.Content = placing ? "Отмена" : "Указать ПК";
        PickOrigin.Visibility = placing || !_mapOrigin.HasValue ? Visibility.Visible : Visibility.Collapsed;
        UpdateMapInfoVisibility();
        ShowMapSummary();
    }

    private void ChooseMapOrigin_Click(object sender, RoutedEventArgs e)
    {
        if (_settingsOpen) CloseSettings();
        SetPlacement(sender != PickOrigin || !_placingLocation);
    }

    private void MapSurface_Down(object sender, System.Windows.Input.MouseButtonEventArgs e)
    {
        if (!_placingLocation) return;
        e.Handled = true;
        Point point = e.GetPosition(MapSurface);
        var position = new HomeLocation.Position(Math.Round(Math.Clamp(89 - (point.Y - 10) / 2, -90, 90), 1),
            Math.Round(Math.Clamp((point.X - 14) / 2.15 - 179, -180, 180), 1));
        if (!HomeLocation.SaveManual(position)) { MapSummary.Text = "Не удалось сохранить точку"; return; }
        
        _locationVersion++;
        _manualLocation = position;
        _placingLocation = false;
        ApplyOrigin(position);
    }

    private void SaveCity_Click(object sender, RoutedEventArgs e)
    {
        if (CityChoice.SelectedItem is not HomeLocation.Position city) return;
        if (!HomeLocation.SaveManual(city)) { LocationStatus.Text = "Не удалось сохранить город"; return; }
        _locationVersion++;
        _manualLocation = city;
        SetPlacement(false);
        ApplyOrigin(city);
    }

    private async void AutoMapOrigin_Click(object sender, RoutedEventArgs e)
    {
        _locationVersion++;
        if (!HomeLocation.SaveManual(null)) { LocationStatus.Text = "Не удалось сбросить точку"; return; }
        _manualLocation = null;
        SetPlacement(false);
        ApplyOrigin(HomeLocation.Default);
        await LocateComputerAsync();
    }
}