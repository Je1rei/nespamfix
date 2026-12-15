using System.IO;
using System.Text.Json.Nodes;
using System.Windows;
using NetFix.Services;
using NetFix.Views;

namespace NetFix;

public partial class MainWindow
{
    private void TgProxySettings_Click(object sender, RoutedEventArgs e)
    {
        if (_tgWsBusy != 0 || _isInstalling || _backupOperationRunning || RefuseWhileBypassBusy()) return;
        string exe = _settings.TgWsProxyPath ?? "";
        var popup = new TgProxyWindow(TgWsProxySettingsService.PathFor(exe), GetInstalledTgWsProxyVersion(exe) ?? "",
            () => _settings.AutostartTgWsProxy, SaveTgProxy)
        { Owner = this };
        bool wasAuto = _settings.AutostartTgWsProxy;
        popup.ShowDialog();
        if (wasAuto != _settings.AutostartTgWsProxy) _ = CheckTgProxyConflictsAsync();
    }

    private async Task<TgProxyConfig> SaveTgProxy(TgProxyConfig before, JsonObject next, bool auto)
    {
        string exe = _settings.TgWsProxyPath ?? "";
        if (_tgWsBusy != 0 || _zapretBusy != 0 || _isInstalling || _backupOperationRunning) throw new InvalidDataException("Дождитесь завершения операции в «Сервисах».");
        if (!File.Exists(exe) || !ForkIdentity.IsOwnedPath(exe) ||
            !string.Equals(before.FileName, TgWsProxySettingsService.PathFor(exe), StringComparison.OrdinalIgnoreCase))
            throw new InvalidDataException("Проверьте путь к TgWsProxy в настройках Nespamfix.");
        bool running = ProxyRunningHere(exe);
        bool autoChanged = auto != _settings.AutostartTgWsProxy;
        bool changed = !JsonNode.DeepEquals(before.Values, next);
        if (!changed && !autoChanged) return before;
        if (changed) TgProxyConfig.Validate(next);
        if (!before.IsCurrent()) throw new InvalidDataException("Настройки изменились. Откройте «Все настройки» и нажмите «Загрузить заново».");
        BeginTgWsOperation(running ? ServiceToggleState.Stopping : ServiceToggleState.Starting);
        try
        {
            var updated = await TgProxyApply.Run(before, next, running && changed,
                async () =>
                {
                    if (ProxyRunningHere(exe)) await KillTgWsProxyProcessesAsync();
                    if (ProxyRunningHere(exe)) throw new InvalidDataException("TgWsProxy не остановился. Настройки не изменены.");
                },
                cfg => StartAndCheckProxy(exe, cfg));
            bool loaded = _settingsLoaded;
            _settingsLoaded = false;
            try
            {
                _settings.AutostartTgWsProxy = auto;
                AutoTgWsCB.IsChecked = auto;
                if (TgProxyConfig.HasBool(next, "check_updates"))
                {
                    _settings.TgWsProxyCheckUpdates = TgProxyConfig.Flag(next, "check_updates");
                    TgWsCheckUpdatesCB.IsChecked = _settings.TgWsProxyCheckUpdates;
                }
                if (TgProxyConfig.HasBool(next, "no_secure")) TgWsNoSecureCB.IsChecked = TgProxyConfig.Flag(next, "no_secure");
                if (!SettingsService.Save(_settings) && autoChanged)
                {
                    _settings.AutostartTgWsProxy = !auto;
                    AutoTgWsCB.IsChecked = !auto;
                    throw new InvalidDataException("Не удалось сохранить автозапуск Nespamfix. Откройте «Все настройки» и нажмите «Загрузить заново» и проверьте параметры прокси.");
                }
            }
            finally { _settingsLoaded = loaded; }
            AppendLog(running && changed ? "TgWsProxy перезапущен с новыми настройками." : "Настройки TgWsProxy сохранены.", "ok");
            return updated;
        }
        catch
        {
            AppendLog("Не удалось применить настройки TgWsProxy. Проверьте состояние прокси.", "warn");
            throw;
        }
        finally { EndTgWsOperation(); }
    }

    private static bool ProxyRunningHere(string exe)
    {
        var processes = ForkIdentity.OwnedProcesses("TgWsProxy");
        try
        {
            if (processes.Any(p => !string.Equals(p.MainModule?.FileName, Path.GetFullPath(exe), StringComparison.OrdinalIgnoreCase)))
                throw new InvalidDataException("Запущена другая копия TgWsProxy. Закройте её и повторите.");
            return processes.Length != 0;
        }
        finally { foreach (var p in processes) p.Dispose(); }
    }

    private static async Task StartAndCheckProxy(string exe, TgProxyConfig cfg)
    {
        int port = TgProxyConfig.Number(cfg.Values, "port");
        using var launch = ForkIdentity.LaunchPortableProxy(exe);
        for (int i = 0; i < 40; i++)
        {
            await Task.Delay(250);
            bool ready = await Task.Run(() =>
            {
                var processes = ForkIdentity.OwnedProcesses("TgWsProxy");
                try
                {
                    return processes.Any(p => string.Equals(p.MainModule?.FileName, Path.GetFullPath(exe), StringComparison.OrdinalIgnoreCase)
                        && ConnectionAnalysisService.GetRawSocketsForPid(p.Id).Any(s => s.Protocol.StartsWith("TCP", StringComparison.Ordinal)
                            && s.LocalPort == port && s.State == "LISTENING"));
                }
                catch (Exception ex) when (ex is InvalidOperationException or System.ComponentModel.Win32Exception) { return false; }
                finally { foreach (var p in processes) p.Dispose(); }
            });
            if (ready) return;
        }
        throw new InvalidDataException("TgWsProxy не открыл порт.");
    }
}
