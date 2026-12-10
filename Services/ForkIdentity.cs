using System.Diagnostics;
using System.IO;

namespace NetFix.Services;

internal static class ForkIdentity
{
    public const string AppName = "Nespamfix";
    public const string OriginalAuthorUrl = "https://github.com/rupleide";
    public const string SourceRepositorySlug = "Je1rei/nespamfix";
    public const string SourceRepositoryUrl = "https://github.com/" + SourceRepositorySlug;
    public const string SourceReleasesUrl = SourceRepositoryUrl + "/releases";
    public const string ZapretRoot = @"C:\Nespamfix\Zapret";
    public const string Zapret2Root = ZapretRoot + @"\v2";

    public static string DataRoot { get; } = Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), AppName);

    public static bool IsOwnedPath(string path) => Path.GetFullPath(path).StartsWith(
        ZapretRoot + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase);

    public static Process[] OwnedProcesses(string name)
    {
        var owned = new List<Process>();
        foreach (var process in Process.GetProcessesByName(Path.GetFileNameWithoutExtension(name)))
        {
            try
            {
                if (process.MainModule?.FileName.StartsWith(ZapretRoot + Path.DirectorySeparatorChar,
                    StringComparison.OrdinalIgnoreCase) == true)
                {
                    owned.Add(process);
                    continue;
                }
            }
            catch (Exception ex) when (ex is System.ComponentModel.Win32Exception or InvalidOperationException) { }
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
        var args = new ProcessStartInfo(path, "--portable")
        {
            WorkingDirectory = Path.GetDirectoryName(path)!,
            UseShellExecute = false,
        };
        return Process.Start(args);
    }
}
