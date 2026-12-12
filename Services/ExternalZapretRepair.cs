using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Security.Principal;
using System.Text.Json.Nodes;
using System.Xml.Linq;
using Microsoft.Win32;

namespace NetFix.Services;

internal static class ExternalZapretRepair
{
    private const string NetFixTask = @"\NetFix";
    private const string StartupRegistryKey = @"SOFTWARE\Microsoft\Windows\CurrentVersion\Run";
    private static readonly StringComparer IgnoreCase = StringComparer.OrdinalIgnoreCase;
    private static readonly string NetFixZapretRoot = @"C:\Zapret\";

    internal sealed record ProcessIdentity(int Pid, string Path, DateTime StartedAt);
    internal sealed record Snapshot(ProcessIdentity[] Zapret, ProcessIdentity[] NetFix, string? LegacyCommand,
        string? ConfiguredZapretDirectory)
    {
        internal string[] Folders => Zapret.Select(process => Path.GetDirectoryName(process.Path)!)
            .Distinct(IgnoreCase).Order(IgnoreCase).ToArray();
        internal bool HasNetFix => NetFix.Length != 0 ||
            Zapret.Any(worker => IsConfiguredNetFixPath(worker.Path, ConfiguredZapretDirectory));
        internal bool HasZapret => Zapret.Length != 0;
    }

    internal static Snapshot Detect() => new(
        new[] { "winws", "winws2" }.SelectMany(name => Find(name, path => !ForkIdentity.IsOwnedPath(path))).ToArray(),
        Find("NetFix", IsNetFixExecutable, currentSessionOnly: true).ToArray(),
        ZapretServiceController.ReadLegacyZapretCommand(),
        ReadNetFixZapretDirectory());

    private static IEnumerable<ProcessIdentity> Find(string name, Func<string, bool> matches, bool currentSessionOnly = false)
    {
        using var current = Process.GetCurrentProcess();
        foreach (var process in Process.GetProcessesByName(name))
        {
            using (process)
            {
                ProcessIdentity? identity = null;
                try
                {
                    if (!process.HasExited && (!currentSessionOnly || process.SessionId == current.SessionId) &&
                        process.MainModule?.FileName is { } path && matches(path))
                        identity = new(process.Id, path, process.StartTime.ToUniversalTime());
                }
                catch (Exception ex) when (ex is Win32Exception or InvalidOperationException or IOException) { }
                if (identity is not null) yield return identity;
            }
        }
    }

    internal static async Task<string?> StopAsync(Snapshot snapshot, bool disableNetFixAutostart, CancellationToken token)
    {
        var errors = new List<string>();
        await StopProcessesAsync(snapshot.NetFix, errors, token);

        string? matchedServicePath = null;
        if (snapshot.LegacyCommand is { } command && ReadExecutable(command) is { } servicePath &&
            !ForkIdentity.IsOwnedPath(servicePath))
        {
            bool matchesWorker = snapshot.Zapret.Any(process => IgnoreCase.Equals(process.Path, servicePath));
            bool knownNetFixService = snapshot.HasNetFix &&
                (servicePath.StartsWith(NetFixZapretRoot, StringComparison.OrdinalIgnoreCase) ||
                    IsConfiguredNetFixPath(servicePath, snapshot.ConfiguredZapretDirectory));
            if (matchesWorker || disableNetFixAutostart && knownNetFixService)
            {
                int previousErrors = errors.Count;
                await StopServiceAsync(command, disableNetFixAutostart && knownNetFixService, errors, token);
                if (errors.Count != previousErrors) matchedServicePath = servicePath;
            }
        }

        await StopProcessesAsync(snapshot.Zapret.Where(process => !IgnoreCase.Equals(process.Path, matchedServicePath)), errors, token);
        if (disableNetFixAutostart && snapshot.HasNetFix)
        {
            for (int attempt = 0; attempt < 8 && Find("NetFix", IsNetFixExecutable, currentSessionOnly: true).Any(); attempt++)
                await Task.Delay(250, token);
            if (Find("NetFix", IsNetFixExecutable, currentSessionOnly: true).Any())
                errors.Add("NetFix всё ещё запущен. Завершите его и проверьте автозапуск снова.");
            else
                await DisableNetFixAutostartAsync(errors, token);
        }

        return errors.Count == 0 ? null : string.Join("\n", errors);
    }

    private static async Task StopProcessesAsync(IEnumerable<ProcessIdentity> processes, List<string> errors, CancellationToken token)
    {
        foreach (var identity in processes)
        {
            token.ThrowIfCancellationRequested();
            try
            {
                using var process = Process.GetProcessById(identity.Pid);
                if (process.HasExited || process.StartTime.ToUniversalTime() != identity.StartedAt ||
                    !IgnoreCase.Equals(process.MainModule?.FileName, identity.Path)) continue;
                process.Kill();
                await process.WaitForExitAsync(token);
            }
            catch (Exception ex) when (ex is ArgumentException or InvalidOperationException) { }
            catch (Win32Exception ex)
            {
                errors.Add($"Не удалось завершить {Path.GetFileName(identity.Path)} (PID {identity.Pid}): {ex.Message}");
            }
        }
    }

    private static async Task StopServiceAsync(string expectedCommand, bool disableBoot, List<string> errors, CancellationToken token)
    {
        if (ZapretServiceController.ReadLegacyZapretCommand() != expectedCommand)
        {
            errors.Add("Служба «zapret» изменилась. Выполните проверку снова.");
            return;
        }
        if (disableBoot)
        {
            var (code, _) = await RunAsync("sc.exe", ["config", "zapret", "start=", "demand"], token);
            if (code != 0) errors.Add("Не удалось выключить запуск службы NetFix Zapret при включении Windows.");
        }
        if (ZapretServiceController.ReadLegacyZapretCommand() != expectedCommand)
        {
            errors.Add("Служба «zapret» изменилась. Выполните проверку снова.");
            return;
        }
        var (stopCode, _) = await RunAsync("sc.exe", ["stop", "zapret"], token);
        if (stopCode is 1060 or 1062) return;
        if (stopCode != 0)
        {
            errors.Add("Не удалось остановить службу «zapret» через диспетчер служб Windows.");
            return;
        }
        for (int attempt = 0; attempt < 20; attempt++)
        {
            if (!ZapretServiceController.ServiceExists(ZapretServiceController.LegacyServiceName) ||
                await ZapretServiceController.QueryStateAsync(ZapretServiceController.LegacyServiceName, token, quiet: true) == "STOPPED")
                return;
            await Task.Delay(250, token);
        }
        errors.Add("Windows не подтвердила остановку службы «zapret».");
    }

    private static async Task DisableNetFixAutostartAsync(List<string> errors, CancellationToken token)
    {
        try
        {
            var (code, xml) = await RunAsync("schtasks.exe", ["/query", "/tn", NetFixTask, "/xml"], token);
            if (code == 0)
            {
                var root = XDocument.Parse(xml).Root;
                var ns = root?.Name.Namespace ?? XNamespace.None;
                var actions = root?.Element(ns + "Actions")?.Elements().ToArray() ?? [];
                var principals = root?.Element(ns + "Principals")?.Elements(ns + "Principal").ToArray() ?? [];
                bool logonTask = root?.Element(ns + "Triggers")?.Elements(ns + "LogonTrigger").Any() == true;
                if (actions is [var action] && action.Name == ns + "Exec" &&
                    action.Element(ns + "Command")?.Value.Trim().Trim('"') is { } executable && IsNetFixExecutable(executable) &&
                    (action.Element(ns + "Arguments")?.Value.Trim() == "--autostart" || logonTask) &&
                    principals is [var principal] && IsCurrentUser(principal.Element(ns + "UserId")?.Value))
                {
                    var (disableCode, _) = await RunAsync("schtasks.exe", ["/change", "/tn", NetFixTask, "/disable"], token);
                    if (disableCode != 0) errors.Add("Не удалось выключить задачу автозапуска NetFix.");
                }
                else errors.Add("Не удалось подтвердить, что задача «NetFix» запускает оригинальный NetFix.");
            }
        }
        catch (Exception ex) when (ex is not OperationCanceledException)
        {
            errors.Add($"Не удалось проверить задачу автозапуска NetFix: {ex.Message}");
        }

        try
        {
            using var registry = Registry.CurrentUser.OpenSubKey(StartupRegistryKey, writable: true);
            if (registry?.GetValue("NetFix") is string command &&
                ReadExecutable(command) is { } path && IsNetFixExecutable(path))
                registry.DeleteValue("NetFix", throwOnMissingValue: false);
        }
        catch (Exception ex)
        {
            errors.Add($"Не удалось изменить запуск NetFix из реестра: {ex.Message}");
        }

        try { UpdateNetFixSettings(); }
        catch (Exception ex)
        {
            errors.Add($"Не удалось обновить настройки автозапуска NetFix: {ex.Message}");
        }
    }

    internal static bool IsCurrentUser(string? user)
    {
        if (string.IsNullOrWhiteSpace(user)) return false;
        using var identity = WindowsIdentity.GetCurrent();
        if (IgnoreCase.Equals(user, identity.Name) || IgnoreCase.Equals(user, identity.User?.Value)) return true;
        try { return new NTAccount(user).Translate(typeof(SecurityIdentifier)).Equals(identity.User); }
        catch (IdentityNotMappedException) { return false; }
    }

    private static void UpdateNetFixSettings()
    {
        string path = NetFixSettingsPath;
        if (!File.Exists(path)) return;
        if (JsonNode.Parse(File.ReadAllText(path)) is not JsonObject settings)
            throw new InvalidDataException("Параметры NetFix должны быть объектом JSON.");
        settings["autostartApp"] = false;
        settings["autostartZapret"] = false;
        settings["skipZapretOnBoot"] = true;
        string temp = $"{path}.{Guid.NewGuid():N}.tmp";
        try
        {
            File.WriteAllText(temp, settings.ToJsonString());
            File.Replace(temp, path, null);
        }
        finally { File.Delete(temp); }
    }

    private static string NetFixSettingsPath => Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "NetFix", "settings.json");

    private static string? ReadNetFixZapretDirectory()
    {
        try
        {
            if (!File.Exists(NetFixSettingsPath)) return null;
            string? path = JsonNode.Parse(File.ReadAllText(NetFixSettingsPath))?["zapretPath"]?.GetValue<string>();
            return path is not null && Path.IsPathFullyQualified(path) && !ForkIdentity.IsOwnedPath(path)
                ? Path.GetDirectoryName(Path.GetFullPath(path)) : null;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or
            System.Text.Json.JsonException or InvalidOperationException or ArgumentException)
        {
            return null;
        }
    }

    private static bool IsConfiguredNetFixPath(string worker, string? directory) =>
        directory is not null && IgnoreCase.Equals(Path.GetDirectoryName(worker), Path.Combine(directory, "bin"));

    private static bool IsNetFixExecutable(string path)
    {
        if (!Path.IsPathFullyQualified(path) || !IgnoreCase.Equals(Path.GetFileName(path), "NetFix.exe") || !File.Exists(path))
            return false;
        return FileVersionInfo.GetVersionInfo(path) is { ProductName: "NetFix", OriginalFilename: "NetFix.dll" or "NetFix.exe" };
    }

    internal static string? ReadExecutable(string command)
    {
        string value = Environment.ExpandEnvironmentVariables(command.Trim());
        int end = value.StartsWith('"') ? value.IndexOf('"', 1) : value.IndexOf(".exe", StringComparison.OrdinalIgnoreCase) + 4;
        if (end < 4) return null;
        string path = value[..end].Trim('"');
        return Path.IsPathFullyQualified(path) ? path : null;
    }

    private static async Task<(int ExitCode, string Output)> RunAsync(string executable, string[] arguments, CancellationToken token)
    {
        var startInfo = new ProcessStartInfo(Path.Combine(Environment.SystemDirectory, executable))
        {
            UseShellExecute = false,
            CreateNoWindow = true,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
        };
        foreach (string argument in arguments) startInfo.ArgumentList.Add(argument);
        using var process = Process.Start(startInfo) ?? throw new InvalidOperationException($"Не удалось запустить {executable}.");
        var output = process.StandardOutput.ReadToEndAsync(token);
        var error = process.StandardError.ReadToEndAsync(token);
        await process.WaitForExitAsync(token);
        await error;
        return (process.ExitCode, await output);
    }
}
