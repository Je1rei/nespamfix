using System.IO;
using Microsoft.Win32;

namespace NetFix.Services.Vpn;

internal sealed class CodexFamily
{
    private static readonly StringComparer IgnoreCase = StringComparer.OrdinalIgnoreCase;
    private static readonly HashSet<string> Helpers = new(IgnoreCase)
    {
        "codex-sandbox", "codex-windows-sandbox", "codex-windows-sandbox-service",
        "codex-windows-sandbox-setup", "codex-command-runner", "codex-code-mode-host",
        "codex-computer-use", "codex-computer-use-swift", "codex-app-server",
    };
    private readonly HashSet<string> _directories = new(IgnoreCase);
    private readonly HashSet<string> _paths = new(IgnoreCase);

    internal static bool IsMember(string name) => IgnoreCase.Equals(name, "codex") || Helpers.Contains(name);
    internal static bool IsHelper(string file) => Helpers.Contains(Path.GetFileNameWithoutExtension(file));

    // The packaged UI may be named ChatGPT.exe. This lookup is strictly for display.
    internal static string? PackageIconPath(string image)
    {
        if (!VpnApplications.IsLocalExecutable(image)) return null;
        const string prefix = @"\WindowsApps\OpenAI.Codex_";
        int start = image.IndexOf(prefix, StringComparison.OrdinalIgnoreCase);
        if (start < 0) return null;
        int boundary = image.IndexOf('\\', start + prefix.Length);
        if (boundary < 0 || !image.AsSpan(boundary).StartsWith(@"\app\", StringComparison.OrdinalIgnoreCase)) return null;
        var app = Path.Combine(image[..boundary], "app");
        foreach (var name in new[] { "ChatGPT.exe", "Codex.exe" })
        {
            var path = Path.Combine(app, name);
            if (File.Exists(path)) return path;
        }
        return null;
    }

    // The Windows service is launched by SCM, often before the desktop app starts.
    internal static string? InstalledRoot()
    {
        try
        {
            using var service = Registry.LocalMachine.OpenSubKey(
                @"SYSTEM\CurrentControlSet\Services\CodexSandboxService.OpenAI.Codex");
            if (service?.GetValue("ImagePath") is not string value) return null;
            string path = value.Trim().Trim('"');
            if (!VpnApplications.IsLocalExecutable(path) ||
                !path.EndsWith(@"\resources\codex-windows-sandbox-service.exe", StringComparison.OrdinalIgnoreCase))
                return null;
            string root = Path.Combine(Path.GetDirectoryName(Path.GetDirectoryName(path))!, "Codex.exe");
            return File.Exists(root) ? root : null;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or System.Security.SecurityException)
        { return null; }
    }

    internal void IncludeRoot(string? path)
    {
        if (path is null || !VpnApplications.IsLocalExecutable(path) || !File.Exists(path) ||
            !IgnoreCase.Equals(Path.GetFileName(path), "codex.exe")) return;
        string directory = Path.GetDirectoryName(Path.GetFullPath(path))!;
        if (!_directories.Add(directory)) return;
        // Restrict generic runtime names to the bundled copies, never all node.exe processes.
        foreach (var folder in new[] { directory, Path.Combine(directory, "resources") })
        {
            foreach (var helper in Helpers) Include(Path.Combine(folder, helper + ".exe"));
            if (!File.Exists(Path.Combine(folder, "codex.exe")) ||
                !IgnoreCase.Equals(Path.GetFileName(folder), "resources")) continue;
            foreach (string relative in new[]
            {
                @"cua_node\bin\node.exe", @"cua_node\bin\node_repl.exe",
                @"cua_node\bin\node_modules\@oai\cua\bin\windows\codex-computer-use.exe",
                @"cua_node\bin\node_modules\@oai\sky\bin\windows\codex-computer-use.exe",
                @"cua_node\bin\node_modules\@oai\sky\bin\windows\swift\x64\codex-computer-use-swift.exe",
                @"plugins\openai-bundled\plugins\chrome\extension-host\windows\x64\extension-host.exe",
            }) Include(Path.Combine(folder, relative));
        }
    }

    private void Include(string path)
    {
        if (File.Exists(path)) _paths.Add(path);
    }

    internal IEnumerable<string> Paths => _paths;
}
