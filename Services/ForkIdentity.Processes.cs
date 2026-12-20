using System.Diagnostics;
using System.IO;

namespace NetFix.Services;

internal static partial class ForkIdentity
{
    public static Process[] OwnedProcesses(string name)
    {
        var owned = new List<Process>();
        bool proxy = TgProxyConflicts.Names.Contains(Path.GetFileNameWithoutExtension(name),StringComparer.OrdinalIgnoreCase);
        var target = proxy ? Path.GetFileNameWithoutExtension(TgProxyConflicts.Expected) : Path.GetFileNameWithoutExtension(name);
        using var current = Process.GetCurrentProcess();
        foreach (var process in Process.GetProcessesByName(target))
        {
            try
            {
                if (process.MainModule?.FileName is string image && IsOwnedPath(image) &&
                    (!proxy || process.SessionId==current.SessionId && TgProxyConflicts.Managed(process,image)))
                {
                    owned.Add(process);
                    continue;
                }
            }
            catch (Exception ex) when (ex is System.ComponentModel.Win32Exception or InvalidOperationException or NotSupportedException) { }
            process.Dispose();
        }
        return owned.ToArray();
    }

    public static bool IsOwnedRunning(string name)
    {
        var processes = OwnedProcesses(name);
        foreach (var process in processes) process.Dispose();
        return processes.Length != 0;
    }

    public static Process? LaunchPortableProxy(string file)
    {
        var path = Path.GetFullPath(file);
        if (!IsOwnedPath(path))
            throw new InvalidOperationException($"Для Nespamfix выберите отдельную копию TgWsProxy из {ZapretRoot}.");
        if (TgWsProxySettingsService.IsRunning())
            throw new InvalidOperationException("TgWsProxy уже запущен. Проверьте копии в «Сервисах».");
        TgProxyConflicts.Configure(path);
        var args = new ProcessStartInfo(path, "--portable")
        {
            WorkingDirectory = Path.GetDirectoryName(path)!,
            UseShellExecute = false,
        };
        return Process.Start(args);
    }
}
