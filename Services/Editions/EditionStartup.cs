using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Security.Principal;
using System.Windows;
using Microsoft.Win32.SafeHandles;
using NetFix.Services.Vpn;
using MessageBox = System.Windows.MessageBox;

namespace NetFix.Services;

internal static class EditionStartup
{
    [DllImport("user32.dll")] private static extern IntPtr GetShellWindow();
    [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr window, out int process);
    [DllImport("advapi32.dll")] private static extern bool OpenProcessToken(SafeProcessHandle process, uint access, out SafeAccessTokenHandle token);

    internal static void VerifyOwner()
    {
        const string error = "Запустите Nespamfix от той же учётной записи Windows, что и рабочий стол.";
        if (GetWindowThreadProcessId(GetShellWindow(), out var pid) == 0) throw new InvalidOperationException(error);
        using var desktop = Process.GetProcessById(pid);
        if (!OpenProcessToken(desktop.SafeHandle, 8, out var token)) throw new InvalidOperationException(error);
        using (token)
        using (var user = new WindowsIdentity(token.DangerousGetHandle()))
        using (var current = WindowsIdentity.GetCurrent())
            if (user.User is null || user.User != current.User) throw new InvalidOperationException(error);
    }

    private static bool RustRunning()
    {
        var peers = Process.GetProcessesByName(System.IO.Path.GetFileNameWithoutExtension(EditionPackage.Executable));
        try { return peers.Any(p => !p.HasExited); }
        finally { foreach (var p in peers) p.Dispose(); }
    }

    // A verified peer can ask the launcher to wait for its normal exit.
    // The PID is only a hint. It never authorizes a transfer or a process kill.
    internal static bool WaitForPeer(string[] args)
    {
        if (args is not ["--classic" or "--update-rust", "--after-rust", var value] ||
            !int.TryParse(value, out var pid) || pid <= 0) return false;
        var peers = Process.GetProcessesByName(System.IO.Path.GetFileNameWithoutExtension(EditionPackage.Executable));
        try
        {
            foreach (var peer in peers)
                if (peer.Id == pid && !peer.HasExited && !peer.WaitForExit(15000))
                    throw new System.IO.IOException("Rust ещё завершает работу.");
        }
        finally { foreach (var peer in peers) peer.Dispose(); }
        return true;
    }

    // Runs on the STA before any profile read or network startup.
    internal static bool OpenClassic(EditionBridge bridge, string[] args, bool openVpn)
    {
        bool automatic = args.Contains("--autostart");
        bool returning = !automatic && (args.Contains("--classic") ||
            System.Windows.Input.Keyboard.Modifiers.HasFlag(System.Windows.Input.ModifierKeys.Shift));
        try
        {
            bool fromRust = WaitForPeer(args);
            if (fromRust) args = [args[0]];
            if (!returning)
            {
                if (!automatic && args is ["--update-rust"] && !RustRunning())
                {
                    try
                    {
                        VerifyOwner();
                        CheckProtection();
                        if (UpdateRust(bridge)) return false;
                    }
                    catch (Exception ex)
                    {
                        ServiceDebugLog.Write("edition", $"Обновление Rust не выполнено ({ex.GetType().Name}).");
                        MessageBox.Show("Не удалось обновить Rust. Запускаю сохранённую версию.", "Nespamfix",
                            MessageBoxButton.OK, MessageBoxImage.Warning);
                    }
                }
                string? action = automatic ? "--startup" : openVpn ? "--vpn" : null;
                Task.Run(() => bridge.LaunchAsync(action, CancellationToken.None)).GetAwaiter().GetResult();
                return false;
            }
            VerifyOwner();
            if (RustRunning())
            {
                MessageBox.Show("Сначала выйдите из Rust через меню в трее. Затем запустите Nespamfix с зажатой Shift.",
                    "Возврат к классической версии", MessageBoxButton.OK, MessageBoxImage.Information);
                return false;
            }
            if (MessageBox.Show("Перенести текущие настройки из Rust и вернуться к классической версии?",
                "Nespamfix", MessageBoxButton.YesNo, MessageBoxImage.Question, MessageBoxResult.No) != MessageBoxResult.Yes)
            {
                if (fromRust)
                    Task.Run(() => bridge.LaunchAsync(null, CancellationToken.None)).GetAwaiter().GetResult();
                return false;
            }
            CheckProtection();
            Task.Run(() => bridge.ReturnAsync(CancellationToken.None)).GetAwaiter().GetResult();
            return true;
        }
        catch (Exception ex)
        {
            ServiceDebugLog.Write("edition", $"Ошибка при смене версии ({ex.GetType().Name}).");
            try
            {
                if (!automatic && !RustRunning())
                {
                    VerifyOwner();
                    CheckProtection();
                    var saved = bridge.Read().Created.ToLocalTime();
                    if (MessageBox.Show($"Rust не подтвердил запуск или перенос. Открыть классическую версию с настройками от {saved:g}?\n\nПоследние изменения останутся в профиле Rust. При возврате они не применятся.",
                        "Восстановление Nespamfix", MessageBoxButton.YesNo, MessageBoxImage.Warning, MessageBoxResult.No) == MessageBoxResult.Yes)
                    {
                        bridge.RecoverClassic();
                        return true;
                    }
                    return false;
                }
            }
            catch (Exception failure)
            {
                ServiceDebugLog.Write("edition", $"Восстановление недоступно ({failure.GetType().Name}).");
            }
            MessageBox.Show("Не удалось переключить версию. Проверьте состояние VPN и киллсвитча, затем выйдите из Rust и запустите Nespamfix, удерживая Shift. Профили сохранены.",
                "Nespamfix", MessageBoxButton.OK, MessageBoxImage.Warning);
            return false;
        }
    }

    private static bool UpdateRust(EditionBridge bridge)
    {
        var token = CancellationToken.None;
        var offer = Task.Run(() => UpdateService.CheckRustAsync(token)).GetAwaiter().GetResult();
        if (!UpdateService.TryRustTag("v" + bridge.Read().Version, out var current) ||
            !UpdateService.TryRustTag("v" + offer.Version, out var next) || next <= current)
        {
            MessageBox.Show("Новых совместимых сборок Rust нет.", "Nespamfix", MessageBoxButton.OK, MessageBoxImage.Information);
            return false;
        }
        if (MessageBox.Show($"Установить обновление Rust v{offer.Version}?", "Nespamfix",
            MessageBoxButton.YesNo, MessageBoxImage.Question, MessageBoxResult.No) != MessageBoxResult.Yes) return false;
        Task.Run(async () =>
        {
            var fresh = await UpdateService.CheckRustAsync(token);
            if (!UpdateService.SameOffer(offer, fresh)) throw new InvalidOperationException("Релиз изменился.");
            var download = await UpdateService.DownloadVerifiedAsync(fresh, offer.Url, cancellationToken: token);
            await bridge.UpdateRustAsync(fresh, download, token);
        }).GetAwaiter().GetResult();
        return true;
    }

    private static void CheckProtection()
    {
        if (VpnRuntime.HasActiveTun || Task.Run(() => VpnRuntime.Instance.IsKillSwitchArmedAsync(CancellationToken.None)).GetAwaiter().GetResult())
            throw new InvalidOperationException("Сначала завершите защищённое подключение.");
    }
}
