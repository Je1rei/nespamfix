using System.Diagnostics;
using System.IO;
using System.Xml.Linq;
using NetFix.Models;

namespace NetFix.Services;

internal static class ClassicAutostart
{
    private static readonly object Gate = new();
    internal static string Profile => Path.Combine(ForkIdentity.DataRoot, "settings.json");
    internal static bool Wanted(AppSettings s) => s.AutostartApp || s.EnableVpn && s.AutostartVpn;

    private static dynamic SchedulerRoot()
    {
        dynamic scheduler = Activator.CreateInstance(Type.GetTypeFromProgID("Schedule.Service", true)!)!;
        scheduler.Connect();
        return scheduler.GetFolder(@"\");
    }

    // Only a missing task is "absent". Propagate access or scheduler errors.
    // Unknown actions, accounts and triggers must never be replaced or deleted.
    internal static string? Read(string taskName)
    {
        dynamic folder = SchedulerRoot();
        string xml;
        try { xml = (string)folder.GetTask(taskName).Xml; }
        catch (Exception ex) when (ex.HResult == unchecked((int)0x80070002)) { return null; }
        var root = XElement.Parse(xml);
        var ns = root.Name.Namespace;
        var actions = root.Element(ns + "Actions")?.Elements().ToArray() ?? [];
        var triggers = root.Element(ns + "Triggers")?.Elements().ToArray() ?? [];
        var principals = root.Element(ns + "Principals")?.Elements().ToArray() ?? [];
        if (actions is not [var action] || action.Name != ns + "Exec" ||
            triggers is not [var trigger] || trigger.Name != ns + "LogonTrigger" ||
            principals is not [var principal] || !ExternalZapretRepair.IsCurrentUser(principal.Element(ns + "UserId")?.Value) ||
            trigger.Element(ns + "UserId") is { } user && !ExternalZapretRepair.IsCurrentUser(user.Value) ||
            action.Element(ns + "Arguments")?.Value.Trim() != "--autostart" ||
            root.Element(ns + "Settings")?.Element(ns + "Enabled")?.Value == "false" ||
            trigger.Element(ns + "Enabled")?.Value == "false")
            return "";
        var path = action.Element(ns + "Command")?.Value.Trim().Trim('"');
        return Path.IsPathFullyQualified(path ?? "") && string.Equals(Path.GetFileName(path), "Nespamfix.exe",
            StringComparison.OrdinalIgnoreCase) ? path : "";
    }

    internal static bool RemoveVerified(string taskName, string expectedPath, string profile)
    {
        lock (Gate)
        {
            dynamic folder = SchedulerRoot();
            if (SettingsService.ReadLoginPreference(profile) != false ||
                !string.Equals(Read(taskName), expectedPath, StringComparison.OrdinalIgnoreCase)) return false;
            folder.DeleteTask(taskName, 0);
            return Read(taskName) is null;
        }
    }

    // Startup and the Settings checkboxes use the same path. Read the persisted
    // choice again inside the lock so an older asynchronous write cannot win.
    internal static bool Reconcile(string taskName, string currentPath, string profile)
    {
        lock (Gate)
        {
            if (!App.TryReadPackagedVersion(currentPath, out var currentVersion) ||
                SettingsService.ReadLoginPreference(profile) is not { } wanted) return false;
            var registered = Read(taskName);
            if (registered == "") return false;
            bool same = string.Equals(registered, currentPath, StringComparison.OrdinalIgnoreCase);
            if (!wanted)
                return registered is null || same && RemoveVerified(taskName, currentPath, profile);
            if (same) return true;
            if (registered != null && File.Exists(registered) &&
                (!App.TryReadPackagedVersion(registered, out var old) ||
                 !currentVersion.CanReplaceAutostart(old, registered))) return false;
            if (SettingsService.ReadLoginPreference(profile) != true ||
                !string.Equals(Read(taskName), registered, StringComparison.OrdinalIgnoreCase)) return false;
            return Create(taskName, currentPath, overwrite: registered != null) &&
                string.Equals(Read(taskName), currentPath, StringComparison.OrdinalIgnoreCase);
        }
    }

    private static bool Create(string taskName, string? exePath, bool overwrite = true)
    {
        if (string.IsNullOrEmpty(exePath)) return false;
        string xmlPath = Path.Combine(Path.GetTempPath(), $"NetFix_autostart_{Guid.NewGuid():N}.xml");
        try
        {
            string user = System.Security.SecurityElement.Escape(System.Security.Principal.WindowsIdentity.GetCurrent().Name) ?? "";
            string command = System.Security.SecurityElement.Escape(exePath) ?? "";
            string xml = $"""
                <?xml version="1.0" encoding="UTF-16"?>
                <Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
                  <Triggers>
                    <LogonTrigger>
                      <Enabled>true</Enabled>
                      <UserId>{user}</UserId>
                    </LogonTrigger>
                  </Triggers>
                  <Principals>
                    <Principal id="Author">
                      <UserId>{user}</UserId>
                      <LogonType>InteractiveToken</LogonType>
                      <RunLevel>HighestAvailable</RunLevel>
                    </Principal>
                  </Principals>
                  <Settings>
                    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
                    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
                    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
                    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
                    <AllowHardTerminate>true</AllowHardTerminate>
                    <StartWhenAvailable>false</StartWhenAvailable>
                    <Enabled>true</Enabled>
                    <Priority>7</Priority>
                  </Settings>
                  <Actions Context="Author">
                    <Exec>
                      <Command>{command}</Command>
                      <Arguments>--autostart</Arguments>
                    </Exec>
                  </Actions>
                </Task>
                """;
            File.WriteAllText(xmlPath, xml, System.Text.Encoding.Unicode);
            using var proc = Process.Start(new ProcessStartInfo(Path.Combine(Environment.SystemDirectory, "schtasks.exe"),
                $"/create /tn \"{taskName}\" /xml \"{xmlPath}\"{(overwrite ? " /f" : "")}")
            {
                UseShellExecute = false,
                CreateNoWindow = true
            });
            if (proc is null) return false;
            if (!proc.WaitForExit(15000))
            {
                proc.Kill();
                return false;
            }
            ServiceDebugLog.Write("autostart", $"Автозапуск: schtasks /xml вернул {proc.ExitCode}");
            return proc.ExitCode == 0;
        }
        catch (Exception ex)
        {
            ServiceDebugLog.Write("autostart", $"Автозапуск: задача из XML не создана: {ex.Message}");
            return false;
        }
        finally
        {
            try { if (File.Exists(xmlPath)) File.Delete(xmlPath); }
            catch (IOException ex) { ServiceDebugLog.Write("autostart", $"Автозапуск: временный файл не удалён: {ex.Message}"); }
        }
    }
}
