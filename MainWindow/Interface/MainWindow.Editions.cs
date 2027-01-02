using System.IO;
using System.Windows;
using NetFix.Services;
using NetFix.Services.Vpn;

namespace NetFix;

public partial class MainWindow
{
    private UpdateService.ReleaseCheck? _rustOffer;
    private CancellationTokenSource? _editionTransfer;
    private bool _checkingRust;
    private DateTime _nextRustCheck;

    private async void RustEdition_VisibilityChanged(object sender, DependencyPropertyChangedEventArgs e)
    {
        if (e.NewValue is true && IsLoaded && _settings.AutoUpdates && DateTime.UtcNow >= _nextRustCheck)
            await RefreshRustEditionAsync();
    }

    private async Task RefreshRustEditionAsync()
    {
        if (_checkingRust || _editionTransfer != null || _exitInProgress) return;
        _checkingRust = true;
        _nextRustCheck = DateTime.UtcNow.AddMinutes(5);
        RustEditionButton.IsEnabled = false;
        RustEditionNote.Text = "Проверяю совместимость…";
        try
        {
            var result = await UpdateService.CheckRustAsync(CancellationToken.None);
            _rustOffer = result.HasUpdate ? result : null;
            RustEditionNote.Text = result.HasUpdate ? (result.IsPreview ? $"Тестовая {result.Version}" : $"Доступна {result.Version}") :
                "Нет подходящей версии";
        }
        catch (Exception ex)
        {
            _rustOffer = null;
            RustEditionNote.Text = "Не удалось проверить сборки Rust";
            ServiceDebugLog.Write("edition", $"Проверка обновлений Rust не выполнена ({ex.GetType().Name}).");
        }
        finally
        {
            _checkingRust = false;
            RustEditionButton.Content = _rustOffer == null ? "Проверить" : "Перейти";
            RustEditionButton.IsEnabled = true;
            RenderServicesUpdate();
        }
    }

    private async void RustEdition_Click(object sender, RoutedEventArgs e)
    {
        if (_editionTransfer != null) { _editionTransfer.Cancel(); return; }
        if (_exitInProgress || _appUpdateBusy || _checkingRust) return;
        if (_rustOffer is not { HasUpdate: true } offer) { await RefreshRustEditionAsync(); return; }
        ShowRustInvitation(offer, automatic: false);
    }

    private bool CanInviteToRust(int checkId) =>
        checkId == _appCheckId && _settings.AutoUpdates && SettingsService.IsOnboarded &&
        IsLoaded && IsVisible && IsActive && WindowState != WindowState.Minimized &&
        !_exitInProgress && !_appUpdateBusy && !_checkingRust && _editionTransfer == null &&
        !_settingsOpen && !_servicesOpen && !_vpnPageOpen && _activeDialogOverlay == null && _configWindow == null &&
        !_isInstalling && !_backupOperationRunning && !_repairBusy && !IsBypassBusy &&
        !IsZapretSwitching && !IsTgWsSwitching && _serverCheckCancellation == null &&
        _experimentalStrategyCancellation == null && !VpnDetails.IsBusy && !VpnDetails.WantsConnection &&
        !VpnDetails.IsArmed && !VpnDetails.ReviewingDisconnect && !VpnRuntime.HasActiveTun;

    private async Task CheckRustInvitationAsync(int checkId)
    {
        if (Environment.GetCommandLineArgs().Any(a => a is "--autostart" or "--classic" or "--vpn") ||
            System.Windows.Input.Keyboard.Modifiers.HasFlag(System.Windows.Input.ModifierKeys.Shift)) return;
        try
        {
            // Give the existing startup prompts priority. Never queue a dialog over another task.
            await Task.Delay(TimeSpan.FromSeconds(5));
            if (!CanInviteToRust(checkId)) return;
            using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(15));
            var offer = await UpdateService.CheckRustAsync(timeout.Token, stableOnly: true);
            if (!CanInviteToRust(checkId) || !UpdateService.ShouldInvite(offer, _settings.RustInvitationSeen)) return;
            EditionStartup.VerifyOwner();
            _rustOffer = offer;
            _nextRustCheck = DateTime.UtcNow.AddMinutes(5);
            RustEditionButton.Content = "Перейти";
            RustEditionNote.Text = $"Доступна {offer.Version}";
            RenderServicesUpdate();
            ShowRustInvitation(offer, automatic: true);
        }
        catch (Exception ex)
        {
            ServiceDebugLog.Write("edition", $"Проверка приглашения Rust завершена ({ex.GetType().Name}).");
        }
    }

    private void ShowRustInvitation(UpdateService.ReleaseCheck offer, bool automatic)
    {
        void Remember()
        {
            if (_settings.RustInvitationSeen == offer.Version) return;
            _settings.RustInvitationSeen = offer.Version;
            if (!SettingsService.Save(_settings))
                AppendLog("Не удалось сохранить выбор версии", "warn");
        }

        ShowDialogCard("Попробуйте Nespamfix на Rust",
            "Версия на Rust работает в 4–10 раз быстрее." +
            $"\n\nВерсия {offer.Version}" + (offer.IsPreview ? " · предварительная сборка" : "") +
            "\n\nNespamfix сохранит копию настроек и перенесёт профиль. Вы сможете вернуться к Classic.",
            "LucideDownload", DialogTone.Normal, "Перейти на Rust", () =>
            {
                Remember();
                _nextRustCheck = DateTime.UtcNow.AddMinutes(5);
                if (!_settingsOpen && !_servicesOpen)
                {
                    OpenSettings();
                    SettingsSectionAbout.BringIntoView();
                }
                _ = SwitchToRustAsync(offer, automatic);
            },
            secondaryText: "Остаться на текущей", onSecondary: Remember,
            onDismiss: () => { }, width: 478, focusSecondary: true);
    }

    private async Task SwitchToRustAsync(UpdateService.ReleaseCheck offer, bool automatic)
    {
        if (_exitInProgress || _appUpdateBusy || _editionTransfer != null || _checkingRust ||
            offer.Asset is not { } asset || _rustOffer != offer || (!_settingsOpen && !_servicesOpen)) return;
        using var cancel = _editionTransfer = new CancellationTokenSource();
        var token = cancel.Token;
        bool switching = false;
        try
        {
            ++_appCheckId;
            SetAppBusy(true);
            RustEditionButton.Content = "Отменить";
            RustEditionNote.Text = "Проверяю выбранную версию…";
            EditionStartup.VerifyOwner();
            var fresh = await UpdateService.CheckRustAsync(token, stableOnly: automatic);
            if (!UpdateService.SameOffer(offer, fresh))
            {
                _rustOffer = null;
                RenderServicesUpdate();
                throw new InvalidOperationException("Состав релиза изменился. Проверьте доступную версию ещё раз.");
            }
            var progress = new Progress<int>(p =>
            {
                if (_editionTransfer == cancel && !switching) RustEditionNote.Text = $"Загружаю Rust · {p}%";
            });
            var download = await UpdateService.DownloadVerifiedAsync(fresh, asset.DownloadUri.AbsoluteUri,
                ((IProgress<int>)progress).Report, token);
            token.ThrowIfCancellationRequested();
            if (_exitInProgress || IsBypassBusy || IsZapretSwitching || IsTgWsSwitching || _repairBusy ||
                _configWindow != null || _serverCheckCancellation != null || _experimentalStrategyCancellation != null ||
                VpnDetails.IsBusy || VpnDetails.ReviewingDisconnect || VpnDetails.ConnectionPhase.Length != 0)
                throw new InvalidOperationException("Дождитесь завершения текущей операции.");
            switching = _exitInProgress = true;
            IsEnabled = false;
            RustEditionNote.Text = "Проверяю профиль и запуск Rust…";
            var vpn = VpnRuntime.Instance;
            if (VpnDetails.WantsConnection || VpnDetails.IsArmed || vpn.IsConnected || vpn.IsRecovering ||
                VpnRuntime.HasActiveTun || await vpn.IsKillSwitchArmedAsync(token))
                throw new InvalidOperationException("Переход приостановлен. Активны VPN или киллсвитч. Завершите подключение в разделе VPN, когда это будет безопасно.");
            if (!VpnDetails.CommitSettings() || !SettingsService.Save(_settings))
                throw new InvalidOperationException("Не удалось сохранить настройки. Переход отменён.");
            // Existing processes stay up. The peer must preserve them or reject
            // the handoff, never spawn a second copy or stop an unrelated service.
            var running = new List<string>();
            if (ZapretServiceController.IsWinwsRunning()) running.Add("zapret");
            if (TgWsProxySettingsService.IsRunning()) running.Add("tgwsproxy");
            await Task.Run(() => EditionBridge.Installed().ActivateAsync(fresh, download, EditionProfile.Keys(), running.ToArray(), token), token);
            _forceClose = true;
            _trayIcon.Visible = false;
            _trayIcon.Dispose();
            System.Windows.Application.Current.Shutdown();
        }
        catch (Exception ex)
        {
            if (switching) { IsEnabled = true; _exitInProgress = false; }
            if (_exitInProgress) return;
            bool cancelled = cancel.IsCancellationRequested;
            string detail = cancelled ? "Загрузка отменена" : ex is InvalidOperationException or InvalidDataException
                ? ex.Message : "Не удалось проверить сборку или перенести профиль. Классическая версия сохранена.";
            RustEditionNote.Text = cancelled ? detail : "Переход не выполнен";
            ServiceDebugLog.Write("edition", $"Переход не завершён ({ex.GetType().Name}).");
            if (!cancelled) ShowNotification("Переход на Rust", detail, isError: false, isWarning: true);
        }
        finally
        {
            _editionTransfer = null;
            if (!_exitInProgress)
            {
                SetAppBusy(false);
                RustEditionButton.Content = _rustOffer == null ? "Проверить" : "Повторить";
            }
        }
    }
}
