using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Runtime.InteropServices;
using System.Runtime.InteropServices.ComTypes;
using System.Text;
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
    private static readonly string[] DiscordEditions = ["Discord", "DiscordCanary", "DiscordPTB"];

    private sealed record InstalledCatalog(long Created, VpnApplication[] Apps);
    private static volatile InstalledCatalog? _displayCatalog;

    // Routing always gets a fresh scan. Only the picker may reuse installed applications.
    public static (VpnApplication[] Applications, ProcessItemModel[] Running, ILookup<int, VpnProcessTree.ChildProcess> Children) List(IEnumerable<string> additionalFiles)
        => Scan(additionalFiles, false, false, null);

    internal static (VpnApplication[] Applications, ProcessItemModel[] Running, ILookup<int, VpnProcessTree.ChildProcess> Children) Scan(
        IEnumerable<string> additionalFiles, bool forDisplay, bool refresh, Action<ProcessItemModel[]>? onRunning)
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
        var catalog = _displayCatalog;
        if (!forDisplay || refresh || catalog is null || Environment.TickCount64 - catalog.Created >= 300_000)
        {
            onRunning?.Invoke(running);
            var installed = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            AddRegisteredApplications(installed);
            var shortcutNames = AddStartMenuApplications(installed);
            AddInstalledApplications(installed, shortcutNames);
            if (CodexFamily.InstalledRoot() is { } codex) installed.Add(codex);
            foreach (var edition in DiscordEditions) AddDiscordFamily(installed, edition);
            var apps = installed.Select(path =>
            {
                var app = Describe(path);
                return shortcutNames.TryGetValue(path, out var label)
                    ? app with { DisplayName = label }
                    : app;
            }).ToArray();
            catalog = new(Environment.TickCount64, apps);
            if (forDisplay) _displayCatalog = catalog;
        }
        foreach (var app in catalog.Apps) images.Remove(app.Image);
        var applications = catalog.Apps.Concat(images.Select(Describe))
            .OrderBy(item => item.Name, StringComparer.CurrentCultureIgnoreCase)
            .ThenBy(item => item.Image, StringComparer.CurrentCultureIgnoreCase).ToArray();
        return (applications, running, VpnProcessTree.ReadLiveChildren());
    }

    private static void AddInstalledApplications(HashSet<string> images, Dictionary<string, string> labels)
    {
        foreach (var hive in new[] { RegistryHive.CurrentUser, RegistryHive.LocalMachine })
        foreach (var view in new[] { RegistryView.Registry64, RegistryView.Registry32 })
        {
            using var root = RegistryKey.OpenBaseKey(hive, view);
            using var index = root.OpenSubKey(@"Software\Microsoft\Windows\CurrentVersion\Uninstall");
            if (index is null) continue;
            foreach (var entry in index.GetSubKeyNames())
            {
                using var key = index.OpenSubKey(entry);
                if (key?.GetValue("DisplayName") is not string label || string.IsNullOrWhiteSpace(label) ||
                    key.GetValue("SystemComponent") is 1) continue;

                string? image = null;
                if (key.GetValue("DisplayIcon") is string icon)
                {
                    // DisplayIcon can be a quoted executable followed by an icon resource index.
                    int comma = icon.LastIndexOf(',');
                    if (comma >= 0 && int.TryParse(icon.AsSpan(comma + 1), NumberStyles.Integer,
                        CultureInfo.InvariantCulture, out _)) icon = icon[..comma];
                    var target = Environment.ExpandEnvironmentVariables(icon.Trim().Trim('"'));
                    if (IsCatalogImage(target)) image = target;
                }

                if (image is null && key.GetValue("InstallLocation") is string location)
                    image = FindInstalledImage(location, label);
                if (image is null) continue;
                images.Add(image);
                labels.TryAdd(image, label.Trim());
            }
        }
    }

    private static string? FindInstalledImage(string location, string label)
    {
        var folder = Environment.ExpandEnvironmentVariables(location.Trim().Trim('"'));
        if (!Path.IsPathFullyQualified(folder) || folder.StartsWith(@"\\", StringComparison.Ordinal) ||
            !Directory.Exists(folder)) return null;

        try
        {
            folder = Path.TrimEndingDirectorySeparator(Path.GetFullPath(folder));
            if (folder.Equals(Path.GetPathRoot(folder), StringComparison.OrdinalIgnoreCase) ||
                folder.Equals(Environment.GetFolderPath(Environment.SpecialFolder.Windows), StringComparison.OrdinalIgnoreCase) ||
                folder.Equals(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles), StringComparison.OrdinalIgnoreCase) ||
                folder.Equals(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFilesX86), StringComparison.OrdinalIgnoreCase) ||
                (File.GetAttributes(folder) & FileAttributes.ReparsePoint) != 0) return null;

            var candidates = Directory.EnumerateFiles(folder, "*.exe", SearchOption.TopDirectoryOnly)
                .Where(IsCatalogImage).Take(65).ToArray();
            if (candidates.Length == 1) return candidates[0];
            if (candidates.Length > 64) return null;
            string expected = NormalizeLabel(label);
            var named = candidates.Where(path => NormalizeLabel(Path.GetFileNameWithoutExtension(path)) == expected)
                .Take(2).ToArray();
            return named.Length == 1 ? named[0] : null;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or ArgumentException) { return null; }
    }

    private static string NormalizeLabel(string label) => string.Concat(label.Where(char.IsLetterOrDigit)).ToUpperInvariant();

    private static bool IsCatalogImage(string target)
    {
        if (!IsLocalExecutable(target) || IsWindowsBinary(target) || !File.Exists(target)) return false;
        string name = Path.GetFileNameWithoutExtension(target);
        return !name.StartsWith("unins", StringComparison.OrdinalIgnoreCase) &&
            !name.Equals("setup", StringComparison.OrdinalIgnoreCase) &&
            !name.Equals("install", StringComparison.OrdinalIgnoreCase) &&
            !name.Equals("update", StringComparison.OrdinalIgnoreCase) &&
            !name.Equals("updater", StringComparison.OrdinalIgnoreCase);
    }

    private static void AddRegisteredApplications(HashSet<string> images)
    {
        foreach (var hive in new[] { RegistryHive.CurrentUser, RegistryHive.LocalMachine })
        foreach (var view in new[] { RegistryView.Registry64, RegistryView.Registry32 })
        {
            using var root = RegistryKey.OpenBaseKey(hive, view);
            using var index = root.OpenSubKey(@"Software\Microsoft\Windows\CurrentVersion\App Paths");
            if (index is null) continue;
            foreach (var entry in index.GetSubKeyNames())
            {
                using var key = index.OpenSubKey(entry);
                if (key?.GetValue(null) is string value)
                {
                    var image = Environment.ExpandEnvironmentVariables(value.Trim().Trim('"'));
                    if (IsLocalExecutable(image) && File.Exists(image))
                        images.Add(image);
                }
            }
        }
    }

    private static Dictionary<string, string> AddStartMenuApplications(HashSet<string> images)
    {
        var labels = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        var options = new EnumerationOptions
        {
            RecurseSubdirectories = true,
            IgnoreInaccessible = true,
            AttributesToSkip = FileAttributes.ReparsePoint,
        };
        foreach (var folder in new[] { Environment.SpecialFolder.Programs, Environment.SpecialFolder.CommonPrograms })
        {
            string root = Environment.GetFolderPath(folder);
            if (!Directory.Exists(root)) continue;
            try
            {
                foreach (var shortcut in Directory.EnumerateFiles(root, "*.lnk", options))
                {
                    if (ReadShortcutTarget(shortcut) is not { } target || !IsCatalogImage(target)) continue;
                    images.Add(target);
                    labels.TryAdd(target, Path.GetFileNameWithoutExtension(shortcut));
                }
            }
            catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { }
        }
        return labels;
    }

    private static string? ReadShortcutTarget(string path)
    {
        object? shortcut = null;
        try
        {
            shortcut = new ShellLink();
            ((IPersistFile)shortcut).Load(path, 0); // STGM_READ
            var target = new StringBuilder(260);
            const uint rawPath = 4;
            int result = ((IShellLink)shortcut).GetPath(target, target.Capacity, IntPtr.Zero, rawPath);
            return result == 0 ? Environment.ExpandEnvironmentVariables(target.ToString()) : null;
        }
        catch (COMException) { return null; }
        finally { if (shortcut is not null) Marshal.FinalReleaseComObject(shortcut); }
    }

    [ComImport, Guid("00021401-0000-0000-C000-000000000046")]
    private class ShellLink { }

    [ComImport, Guid("000214F9-0000-0000-C000-000000000046"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IShellLink
    {
        [PreserveSig]
        int GetPath([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder target, int capacity, IntPtr findData, uint flags);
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

    internal static string[] ResolveDirectDiscordPaths(IEnumerable<string> selected, IEnumerable<string> selectedDescendants)
    {
        var names = selected.ToHashSet(StringComparer.OrdinalIgnoreCase);
        var descendants = selectedDescendants.ToHashSet(StringComparer.OrdinalIgnoreCase);
        var images = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        foreach (var edition in DiscordEditions)
        {
            if (!names.Contains(edition + ".exe")) AddDiscordFamily(images, edition);
        }
        images.ExceptWith(descendants);
        return images.Order(StringComparer.OrdinalIgnoreCase).ToArray();
    }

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
