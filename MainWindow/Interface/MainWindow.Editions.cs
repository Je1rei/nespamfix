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
            RustEditionNote.Text = result.HasUpdate ? $"Доступна v{result.Version} · можно вернуться" :
                "Совместимых сборок пока нет";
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
        }
    }

    private async void RustEdition_Click(object sender, RoutedEventArgs e)
    {
        if (_editionTransfer != null) { _editionTransfer.Cancel(); return; }
        if (_exitInProgress || _appUpdateBusy || _checkingRust) return;
        if (_rustOffer is not { Asset: { } asset } offer) { await RefreshRustEditionAsync(); return; }
        if (!await ShowConfirmDialogAsync($"Перейти на v{offer.Version}?",
            "Это тестовая версия. Nespamfix сохранит копию настроек, перенесёт профиль и откроет Rust. " +
            "Дальше вы будете получать обновления Rust.\n\nВернуться можно в настройках Rust или при запуске Nespamfix с зажатой Shift.",
            "Перейти", "Остаться")) return;
        if (_exitInProgress || _appUpdateBusy || _editionTransfer != null) return;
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
            var fresh = await UpdateService.CheckRustAsync(token);
            if (!UpdateService.SameOffer(offer, fresh))
            {
                _rustOffer = null;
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
