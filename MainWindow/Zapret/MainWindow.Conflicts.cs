using System.Diagnostics;
using System.IO;
using Microsoft.Win32;
using NetFix.Services;

namespace NetFix;

public partial class MainWindow
{
    private static readonly TimeSpan ConflictCheckDelay = TimeSpan.FromSeconds(4);
    private bool _antivirusHelpShown;
    private string? _pendingConflicts;

    private async Task CheckStaleAutostartAsync()
    {
        if (WantsAutostart) return;
        var path = await Task.Run(() => ReadAutostartTaskCommand(ForkIdentity.AppName));
        using var key = Registry.CurrentUser.OpenSubKey(@"SOFTWARE\Microsoft\Windows\CurrentVersion\Run");
        bool legacy = HasLegacyAutostart(key);
        bool differentCopy = !string.IsNullOrEmpty(path) &&
            !string.Equals(path, Environment.ProcessPath, StringComparison.OrdinalIgnoreCase) &&
            (!File.Exists(path) || App.TryReadPackagedVersion(path, out _));
        if ((!legacy && !differentCopy) || WantsAutostart) return;
        UncloakAfterTrayStart();
        string reason = differentCopy ? $"В планировщике осталась другая копия Nespamfix:\n{path}" : "";
        if (legacy) reason += "\nВ реестре осталась запись запуска Nespamfix.";
        UiLog("Автозапуск выключен, но найдена другая запись запуска Nespamfix.");
        if (!await AskStartupAsync("Отключить старый автозапуск?", reason.Trim() +
            "\n\nАвтозапуск выключен в настройках. Убрать эти записи из автозагрузки Windows?",
            "Отключить", confirm: true) || WantsAutostart) return;
        if (differentCopy && path == await Task.Run(() => ReadAutostartTaskCommand(ForkIdentity.AppName)) && !WantsAutostart)
        {
            using var process = Process.Start(new ProcessStartInfo(
                System.IO.Path.Combine(Environment.SystemDirectory, "schtasks.exe"), "/delete /tn \\Nespamfix /f")
                { CreateNoWindow = true, UseShellExecute = false });
            if (process == null) throw new IOException("Не удалось открыть планировщик.");
            await process.WaitForExitAsync();
            if (process.ExitCode != 0) throw new IOException("Не удалось удалить старую задачу.");
        }
        if (legacy && !WantsAutostart) RemoveLegacyAutostart();
    }

    private async Task CheckStartupConflictsAsync()
    {
        try { await CheckStaleAutostartAsync(); }
        catch (Exception ex)
        {
            UiLog($"Проверка автозапуска: {ex.Message}");
            ShowNotification("Автозапуск", "Не удалось проверить старые записи Windows.", isError: true);
        }
        try
        {
            while (true)
            {
                using var scan = new CancellationTokenSource(TimeSpan.FromSeconds(10));
                var external = await Task.Run(() => ExternalZapretRepair.DetectAsync(scan.Token));
                bool service = ZapretServiceController.ServiceExists(ZapretServiceController.LegacyServiceName);
                bool running = external.HasZapret || external.HasRunningNetFix;
                if (!running && !service && !external.HasAutostart) return;

                UncloakAfterTrayStart();
                var messages = new List<string>();
                if (external.NetFix.Length > 0) messages.Add("Работает NetFix.");
                if (external.HasZapret)
                    messages.Add("Работает внешний Zapret.\n" + string.Join("\n", external.Folders.Take(3)));
                if (external.HasAutostart) messages.Add("NetFix запускается при входе в Windows.");
                if (service) messages.Add("Служба «zapret» мешает проверке стратегий Nespamfix.");
                if (service && external.LegacyCommand is null)
                    messages.Add("Не удалось подтвердить путь службы. Проверьте её в «Службах» Windows.");
                bool canRemove = service && external.LegacyCommand is not null && AdminRights.IsElevated;
                string action = running ? "Завершить" : external.HasAutostart ? "Выключить автозапуск"
                    : canRemove ? "Удалить" : "Проверить снова";
                UiLog($"Конфликт при запуске: NetFix={external.NetFix.Length}, автозапуск={external.HasAutostart}, Zapret={external.Zapret.Length}, служба={service}.");
                if (!await AskStartupAsync("Проверка перед запуском", string.Join("\n\n", messages), action)) return;

                string? error;
                if (running || external.HasAutostart)
                {
                    System.Windows.Controls.CheckBox? toggle = null;
                    var option = running && external.HasNetFix
                        ? CreateDialogSwitch("Выключить автозапуск NetFix и его Zapret", false, out toggle)
                        : null;
                    string title = running ? "Завершить найденные процессы?" : "Выключить автозапуск NetFix?";
                    string body = running ? "Обход через перечисленные программы остановится."
                        : "NetFix и его Zapret перестанут запускаться автоматически. Файлы останутся на диске.";
                    if (!await AskStartupAsync(title, body, action, confirm: true, extra: option)) continue;
                    using var stop = new CancellationTokenSource(TimeSpan.FromSeconds(30));
                    error = await ExternalZapretRepair.StopAsync(external, !running || toggle?.IsChecked == true, stop.Token);
                }
                else if (canRemove)
                {
                    if (!await AskStartupAsync("Остановить и удалить службу «zapret»?",
                        "Файлы и настройки останутся на диске. Для повторного запуска службы её придётся зарегистрировать заново.",
                        "Остановить и удалить", confirm: true)) continue;
                    using var remove = new CancellationTokenSource(TimeSpan.FromSeconds(25));
                    error = await ZapretServiceController.RemoveLegacyServiceAsync(remove.Token, external.LegacyCommand);
                }
                else continue;
                if (error is not null && !await AskStartupAsync("Не удалось устранить конфликт", error, "Проверить снова")) return;
            }
        }
        catch (Exception ex)
        {
            UiLog($"Проверка при запуске: {ex.Message}");
            ShowNotification("Проверка конфликтов", "Не удалось завершить проверку. Подробности в журнале.", isError: true);
        }
    }

    private Task<bool> AskStartupAsync(string title, string message, string action, bool confirm = false,
        System.Windows.UIElement? extra = null)
    {
        var answer = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
        ShowDialogCard(title, message, "LucideTriangleAlert", confirm ? DialogTone.Error : DialogTone.Warning,
            action, () => answer.TrySetResult(true), confirm ? "Отмена" : "Пропустить",
            () => answer.TrySetResult(false), extra: extra, width: 470);
        return answer.Task;
    }

    private async Task CheckConflictingProgramsAsync()
    {
        try
        {
            await Task.Delay(ConflictCheckDelay);
            var found = await Task.Run(() => ConflictDetector.Find(_settings.ZapretPath, _settings.TgWsProxyPath));
            string signature = string.Join("; ", found);
            if (found.Count == 0 || signature == _settings.AcknowledgedConflicts)
            {
                if (found.Count == 0 && _settings.AcknowledgedConflicts.Length > 0)
                {
                    _settings.AcknowledgedConflicts = "";
                    SettingsService.Save(_settings);
                }
                return;
            }

            AppendLog($"Могут мешать обходу: {signature}", "warn", activityText: "Найдены мешающие программы");
            if (!_settings.ShowConflictWarning) return;
            _pendingConflicts = signature;
            ShowPendingConflicts();
        }
        catch (Exception ex)
        {
            UiLog($"Проверка мешающих программ: {ex.Message}");
        }
    }

    private void ShowPendingConflicts()
    {
        if (_pendingConflicts is not { } signature || !IsVisible || _activeDialogOverlay is not null) return;
        _pendingConflicts = null;

        ShowDialogCard(
            "Мешающие программы",
            $"Одновременно с Nespamfix работают: {signature}.\n\nОни могут ломать обход блокировок. Если что-то не открывается, закройте их и включите обход снова.",
            "LucideTriangleAlert",
            DialogTone.Warning,
            "Понятно",
            null,
            secondaryText: null,
            linkText: "Больше не показывать",
            onLink: () =>
            {
                _settings.ShowConflictWarning = false;
                SettingsService.Save(_settings);
                AppendLog("Предупреждение о мешающих программах отключено, они по-прежнему пишутся в журнал", "info");
            });
        _settings.AcknowledgedConflicts = signature;
        SettingsService.Save(_settings);
    }

    private void OfferAntivirusHelp(string? error)
    {
        if (_antivirusHelpShown || _activeDialogOverlay is not null || error?.Contains("антивирус", StringComparison.OrdinalIgnoreCase) != true) return;
        _antivirusHelpShown = true;

        ShowDialogCard(
            "Возможно, мешает антивирус",
            "Zapret не поднялся. Nespamfix не может точно определить причину, но часто это антивирус: он блокирует WinDivert, драйвер, через который работает Zapret.\n\n" +
            $"1. Защитник Windows: «Защита от вирусов и угроз» → «Управление настройками» → «Добавление или удаление исключений» → папка {ZapretPaths.RootV1}.\n" +
            $"2. Другой антивирус: добавьте {ZapretPaths.RootV1} в исключения в его настройках.\n" +
            "3. Если файлы уже удалены, восстановите их из карантина или переустановите компоненты.",
            "LucideShield",
            DialogTone.Warning,
            "Открыть Защитник",
            OpenDefenderSettings);
    }

    private void OpenDefenderSettings()
    {
        try
        {
            Process.Start(new ProcessStartInfo("windowsdefender://threatsettings") { UseShellExecute = true });
        }
        catch (Exception ex)
        {
            AppendLog($"Не удалось открыть настройки Защитника: {ex.Message}", "error");
        }
    }
}
