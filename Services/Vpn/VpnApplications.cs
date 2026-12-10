using System.Diagnostics;
using System.IO;
using System.Windows.Media;
using Microsoft.Win32;
using NetFix.Models;

namespace NetFix.Services.Vpn;

internal sealed record VpnApplication(string Name, string Image, string? DisplayName)
{
    public ImageSource? Icon { get; init; }
}

internal static class VpnApplications
{
    public static (VpnApplication[] Applications, ProcessItemModel[] Running, ILookup<int, VpnProcessTree.ChildProcess> Children) List(IEnumerable<string> additionalFiles)
    {
        var images = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        foreach (var path in additionalFiles)
            if (IsLocalExecutable(path) && File.Exists(path)) images.Add(path);
        var running = ConnectionAnalysisService.GetRoutingProcessGroups()
            .Where(group => group.ExecutablePaths.Any(path => IsLocalExecutable(path) && !IsWindowsBinary(path)))
            .ToArray();
        foreach (var group in running)
        {
            foreach (var path in group.ExecutablePaths.Where(path => IsLocalExecutable(path) && !IsWindowsBinary(path)))
                images.Add(path);
        }
        foreach (var root in new[] { Registry.CurrentUser, Registry.LocalMachine })
        {
            using var index = root.OpenSubKey(@"Software\Microsoft\Windows\CurrentVersion\App Paths");
            if (index is null) continue;
            foreach (var entry in index.GetSubKeyNames())
            {
                using var key = index.OpenSubKey(entry);
                if (key?.GetValue(null) is string value)
                {
                    var image = Environment.ExpandEnvironmentVariables(value.Trim('"'));
                    if (image.EndsWith(".exe", StringComparison.OrdinalIgnoreCase) && File.Exists(image))
                        images.Add(image);
                }
            }
        }
        AddDiscordFamily(images, "Discord");
        AddDiscordFamily(images, "DiscordCanary");
        AddDiscordFamily(images, "DiscordPTB");
        var applications = images.Select(Describe)
            .OrderBy(item => item.Name, StringComparer.CurrentCultureIgnoreCase)
            .ThenBy(item => item.Image, StringComparer.CurrentCultureIgnoreCase).ToArray();
        return (applications, running, VpnProcessTree.ReadLiveChildren());
    }

    internal static bool IsLocalExecutable(string path) => Path.IsPathFullyQualified(path) &&
        !path.StartsWith(@"\\", StringComparison.Ordinal) &&
        path.EndsWith(".exe", StringComparison.OrdinalIgnoreCase);

    internal static VpnApplication Describe(string path) => IsLocalExecutable(path)
        ? new VpnApplication(Path.GetFileName(path), path, ReadDescription(path)) { Icon = ConnectionAnalysisService.GetIconForProcess(path) }
        : new VpnApplication(Path.GetFileName(path), path, null);

    private static string? ReadDescription(string path)
    {
        try { return FileVersionInfo.GetVersionInfo(path).FileDescription?.Trim(); }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or System.ComponentModel.Win32Exception) { return null; }
    }

    private static bool IsWindowsBinary(string path) =>
        path.StartsWith(Environment.GetFolderPath(Environment.SpecialFolder.Windows) + Path.DirectorySeparatorChar,
            StringComparison.OrdinalIgnoreCase);

    private static void AddDiscordFamily(HashSet<string> images, string app)
    {
        var root = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), app);
        if (!Directory.Exists(root)) return;
        foreach (var folder in Directory.EnumerateDirectories(root, "app-*"))
        {
            var file = Path.Combine(folder, app + ".exe");
            if (File.Exists(file)) images.Add(file);
        }
    }
}
