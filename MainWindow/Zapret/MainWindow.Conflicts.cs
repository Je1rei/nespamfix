using System.Diagnostics;
using NetFix.Services;

namespace NetFix;

public partial class MainWindow
{
    private static readonly TimeSpan ConflictCheckDelay = TimeSpan.FromSeconds(4);
    private bool _antivirusHelpShown;
    private string? _pendingConflicts;

    private async Task CheckFirstZapretConflictsAsync()
    {
        try
        {
            var (external, hasLegacyService, legacyCommand) = await Task.Run(() =>
                (ExternalZapretRepair.Detect(),
                    ZapretServiceController.ServiceExists(ZapretServiceController.LegacyServiceName),
                    ZapretServiceController.ReadLegacyZapretCommand()));
            bool running = external.HasZapret || external.HasNetFix;
            if (!running && !hasLegacyService)
            {
                CompleteFirstZapretConflictCheck();
                return;
            }

            var messages = new List<string>();
            if (running)
            {
                string program = external.HasNetFix ? "Работает NetFix." : "Работает Zapret из другой установки.";
                string folders = external.Folders.Length > 0 ? $"\n\nПапки запущенных копий\n{string.Join("\n", external.Folders)}" : "";
                messages.Add($"{program} Его можно завершить из этого окна.{folders}");
            }
            if (hasLegacyService)
                messages.Add("В Windows осталась служба «zapret». Пока она зарегистрирована, штатная проверка стратегий Nespamfix недоступна.");
            if (legacyCommand is not null && !AdminRights.IsElevated)
                messages.Add("Для удаления службы запустите Nespamfix от имени администратора.");
            if (hasLegacyService && legacyCommand is null)
                messages.Add("Проверьте путь службы «zapret» в оснастке «Службы» Windows. Nespamfix не смог подтвердить, что она запускает Zapret.");

            bool canRemove = legacyCommand is not null && AdminRights.IsElevated;
            string primary = running ? "Завершить" : canRemove ? "Удалить" : "Проверить снова";
            Action action = running ? () => ConfirmExternalZapretStop(external)
                : canRemove ? () => ConfirmFirstLegacyZapretRemoval(legacyCommand!)
                : () => _ = CheckFirstZapretConflictsAsync();
            ShowDialogCard("Проверка Zapret перед запуском", string.Join("\n\n", messages),
                "LucideTriangleAlert", DialogTone.Warning,
                primary, action,
                secondaryText: "Пропустить", onSecondary: CompleteFirstZapretConflictCheck);
        }
        catch (Exception ex)
        {
            ServiceDebugLog.Write("zapret", $"Первичная проверка конфликтов не выполнена: {ex.Message}");
        }
    }

    private void ConfirmExternalZapretStop(ExternalZapretRepair.Snapshot external)
    {
        System.Windows.Controls.CheckBox? autostart = null;
        var option = external.HasNetFix
            ? CreateDialogSwitch("Выключить автозапуск NetFix и его Zapret", false, out autostart)
            : null;
        string title = external.HasNetFix ? "Завершить NetFix?" : "Остановить внешний Zapret?";
        ShowDialogCard(title, "Nespamfix завершит найденные процессы. Обход через них остановится.",
            "LucideTriangleAlert", DialogTone.Error, "Завершить",
            () => _ = StopExternalZapretAndCheckAsync(external, autostart?.IsChecked == true),
            onSecondary: () => _ = CheckFirstZapretConflictsAsync(), extra: option);
    }

    private async Task StopExternalZapretAndCheckAsync(ExternalZapretRepair.Snapshot external, bool disableAutostart)
    {
        string? error;
        using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(30));
        try { error = await ExternalZapretRepair.StopAsync(external, disableAutostart, timeout.Token); }
        catch (OperationCanceledException) { error = "Windows не подтвердила завершение процессов вовремя."; }
        catch (Exception ex) { error = ex.Message; }
        if (error is null)
        {
            await CheckFirstZapretConflictsAsync();
            return;
        }
        ServiceDebugLog.Write("zapret", $"Устранение внешнего конфликта: {ServiceDebugLog.Compact(error)}");
        ShowDialogCard("Не удалось устранить конфликт Zapret", error, "LucideCircleAlert", DialogTone.Error,
            "Проверить снова", () => _ = CheckFirstZapretConflictsAsync(),
            secondaryText: "Пропустить", onSecondary: CompleteFirstZapretConflictCheck);
    }

    private void ConfirmFirstLegacyZapretRemoval(string command)
    {
        ShowDialogCard("Остановить и удалить службу «zapret»?",
            "Обход через эту службу остановится. Файлы и настройки останутся на диске. Чтобы снова запускать эту установку как службу, её нужно будет зарегистрировать заново.",
            "LucideTriangleAlert", DialogTone.Error, "Остановить и удалить",
            () => _ = RemoveFirstLegacyZapretServiceAsync(command), onSecondary: () => _ = CheckFirstZapretConflictsAsync());
    }

    private async Task RemoveFirstLegacyZapretServiceAsync(string command)
    {
        string? error;
        using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(25));
        try { error = await ZapretServiceController.RemoveLegacyServiceAsync(timeout.Token, command); }
        catch (OperationCanceledException) { error = "Windows не подтвердила удаление службы вовремя."; }
        catch (Exception ex) { error = ex.Message; }
        if (error is not null)
        {
            ShowDialogCard("Не удалось удалить службу Zapret", error, "LucideCircleAlert", DialogTone.Error,
                "Проверить снова", () => _ = CheckFirstZapretConflictsAsync(),
                secondaryText: "Пропустить", onSecondary: CompleteFirstZapretConflictCheck);
            return;
        }

        ServiceDebugLog.Write("zapret", "Служба «zapret» удалена с подтверждением при первичной проверке.");
        await CheckFirstZapretConflictsAsync();
    }

    private void CompleteFirstZapretConflictCheck()
    {
        _settings.FirstZapretConflictCheckCompleted = true;
        SettingsService.Save(_settings);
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
