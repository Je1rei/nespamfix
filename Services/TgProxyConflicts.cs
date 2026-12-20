using System.Diagnostics;
using System.IO;
using System.Xml.Linq;
using Microsoft.Win32;
using static NetFix.Services.ExternalZapretRepair;

namespace NetFix.Services;

// Native TgWsProxy registers its own executable without --portable, sometimes
// under the same name as our copy. Decide by path and arguments, never the Run value name.
internal static class TgProxyConflicts
{
    internal enum Source { Run, Shortcut, LogonTask }
    internal sealed record Entry(Source Source, string Name, string Exe, string Original);
    internal sealed record Snapshot(ProcessIdentity[] Processes, Entry[] Entries)
    {
        internal bool Any => Processes.Length + Entries.Length > 0;
    }

    private const string Run = @"SOFTWARE\Microsoft\Windows\CurrentVersion\Run";
    internal static readonly string[] Names = ["TgWsProxy", "tg-ws-proxy", "tg_ws_proxy"];
    private static readonly StringComparer Same = StringComparer.OrdinalIgnoreCase;
    private static readonly string Startup = Environment.GetFolderPath(Environment.SpecialFolder.Startup);
    internal static string Expected { get; private set; } = Path.Combine(ForkIdentity.ZapretRoot, "TgWsProxy.exe");
    private static ProcessIdentity[] _native = [];

    internal static void Configure(string? file)
    {
        Expected = !string.IsNullOrWhiteSpace(file) && IsProxy(file) && ForkIdentity.IsOwnedPath(file)
            ? Path.GetFullPath(file) : Path.Combine(ForkIdentity.ZapretRoot, "TgWsProxy.exe");
    }

    internal static bool IsProxy(string? path) => path != null && Path.IsPathFullyQualified(path)
        && Names.Any(n => Same.Equals(Path.GetFileName(path), n + ".exe"));
    internal static string? CommandPath(string command)
    {
        string value = Environment.ExpandEnvironmentVariables(command.Trim());
        if (value.StartsWith('"'))
        {
            int end = value.IndexOf('"', 1);
            if (end < 2 || end + 1 < value.Length && !char.IsWhiteSpace(value[end + 1])) return null;
        }
        else
        {
            int end = value.IndexOf(".exe", StringComparison.OrdinalIgnoreCase);
            if (end < 0 || end + 4 < value.Length && !char.IsWhiteSpace(value[end + 4])) return null;
        }
        var path = ReadExecutable(value);
        return IsProxy(path) ? Path.GetFullPath(path!) : null;
    }

    internal static bool Managed(Process p, string path) =>
        Same.Equals(Expected, path) && !_native.Any(n => n.Pid == p.Id && n.StartedAt == p.StartTime.ToUniversalTime());

    internal static string? TaskTarget(string xml)
    {
        var root = XDocument.Parse(xml).Root;
        if (root == null) return null;
        var ns = root.Name.Namespace;
        var actions = root.Element(ns + "Actions")?.Elements().ToArray();
        var triggers = root.Element(ns + "Triggers")?.Elements().ToArray();
        var principals = root.Element(ns + "Principals")?.Elements().ToArray();
        if (actions is not [var action] || action.Name != ns + "Exec" ||
           action.Element(ns + "Command")?.Value is not string command || CommandPath(command) is not string exe ||
           triggers is not [var trigger] || trigger.Name != ns + "LogonTrigger" ||
           principals is not [var principal] || !IsCurrentUser(principal.Element(ns + "UserId")?.Value) ||
           trigger.Element(ns + "UserId") is { } user && !IsCurrentUser(user.Value) ||
           trigger.Element(ns + "Enabled")?.Value == "false" || root.Element(ns + "Settings")?.Element(ns + "Enabled")?.Value == "false") return null;
        return exe;
    }

    static dynamic Com(string name) => Activator.CreateInstance(Type.GetTypeFromProgID(name, true)!)!;

    static ProcessIdentity[] NativeCopies(ProcessIdentity[] processes)
    {
        List<ProcessIdentity> native = [];
        foreach (var p in processes.Where(p => Same.Equals(p.Path, Expected)))
        {
            // PyInstaller can have a parent and child with the same executable.
            // Neither process count nor a shared mutex identifies a duplicate.
            try
            {
                dynamic wmi = Com("WbemScripting.SWbemLocator").ConnectServer(".", @"root\cimv2");
                foreach (dynamic row in wmi.ExecQuery($"SELECT CommandLine FROM Win32_Process WHERE ProcessId={p.Pid}"))
                {
                    if (row.CommandLine is string command && !string.IsNullOrWhiteSpace(command) &&
                       !command.Split([' ', '\t'], StringSplitOptions.RemoveEmptyEntries).Any(a => Same.Equals(a.Trim('"'), "--portable")))
                        native.Add(p);
                }
            }
            catch (Exception ex) { ServiceDebugLog.Write("tgws", "Не удалось проверить режим запуска: " + ex.GetType().Name); }
        }
        return native.ToArray();
    }

    internal static Snapshot Detect()
    {
        var all = Names.SelectMany(n => Find(n, IsProxy, true)).ToArray();
        _native = NativeCopies(all);
        List<Entry> entries = [];
        using (var key = Registry.CurrentUser.OpenSubKey(Run))
        {
            if (key != null)
                foreach (var name in key.GetValueNames())
                {
                    try
                    {
                        if (key.GetValue(name, null, RegistryValueOptions.DoNotExpandEnvironmentNames) is string cmd && CommandPath(cmd) is string exe)
                            entries.Add(new(Source.Run, name, exe, cmd));
                    }
                    catch (Exception ex) { ServiceDebugLog.Write("tgws", "Автозагрузка: " + ex.GetType().Name); }
                }
        }
        if (Directory.Exists(Startup))
        {
            foreach (var file in Directory.EnumerateFiles(Startup, "*.lnk"))
            {
                try
                {
                    dynamic link = Com("WScript.Shell").CreateShortcut(file);
                    string target = link.TargetPath;
                    if (IsProxy(target)) entries.Add(new(Source.Shortcut, file, target, target + "\n" + (string)link.Arguments));
                }
                catch (Exception ex) { ServiceDebugLog.Write("tgws", "Ярлык автозапуска: " + ex.GetType().Name); }
            }
        }
        try
        {
            dynamic scheduler = Com("Schedule.Service");
            scheduler.Connect();
            dynamic root = scheduler.GetFolder(@"\");
            foreach (dynamic task in root.GetTasks(1))
            {
                try
                {
                    if (!(bool)task.Enabled) continue;
                    string xml = task.Xml;
                    if (!Names.Any(n => xml.Contains(n + ".exe", StringComparison.OrdinalIgnoreCase))) continue;
                    if (TaskTarget(xml) is string target) entries.Add(new(Source.LogonTask, (string)task.Path, target, xml));
                }
                catch (Exception ex) { ServiceDebugLog.Write("tgws", "Задача входа: " + ex.GetType().Name); }
            }
        }
        catch (Exception ex) { ServiceDebugLog.Write("tgws", "Планировщик: " + ex.GetType().Name); }
        return new(all.Where(p => !Same.Equals(p.Path, Expected) || _native.Contains(p)).ToArray(), entries.ToArray());
    }

    internal static async Task<string?> Fix(Snapshot snapshot, bool stop, bool disable, CancellationToken token)
    {
        List<string> errors = [];
        if (stop)
        {
            var current = Detect();
            if (snapshot.Processes.Any(p => !current.Processes.Contains(p) && ProcessStillExists(p)))
                return "Изменился режим запуска TgWsProxy. Повторите проверку.";
            await StopProcessesAsync(snapshot.Processes.Intersect(current.Processes), errors, token);
        }
        if (disable)
        {
            foreach (var e in snapshot.Entries)
            {
                token.ThrowIfCancellationRequested();
                try
                {
                    if (!Disable(e)) errors.Add("Запись изменилась. Повторите проверку автозагрузки.");
                }
                catch { errors.Add("Не удалось отключить запись автозагрузки TgWsProxy. Проверьте права доступа."); }
            }
        }
        return errors.Count == 0 ? null : string.Join("\n", errors.Distinct());
    }

    static bool ProcessStillExists(ProcessIdentity p)
    {
        try { using var process = Process.GetProcessById(p.Pid); return !process.HasExited && process.StartTime.ToUniversalTime() == p.StartedAt; }
        catch (ArgumentException) { return false; }
    }

    internal static bool DisableRun(RegistryKey key, string name, string expected, string exe)
    {
        if (key.GetValue(name, null, RegistryValueOptions.DoNotExpandEnvironmentNames) is not string now) return true;
        if (now != expected || !Same.Equals(CommandPath(now), exe)) return false;
        key.DeleteValue(name, false);
        return true;
    }

    private static bool Disable(Entry e)
    {
        if (!IsProxy(e.Exe)) return false;
        switch (e.Source)
        {
            case Source.Run:
                using (var key = Registry.CurrentUser.OpenSubKey(Run, true))
                    return key == null || DisableRun(key, e.Name, e.Original, e.Exe);
            case Source.Shortcut:
                if (!File.Exists(e.Name)) return true;
                if (!Same.Equals(Path.GetDirectoryName(Path.GetFullPath(e.Name)), Startup) || !Same.Equals(Path.GetExtension(e.Name), ".lnk")) return false;
                dynamic link = Com("WScript.Shell").CreateShortcut(e.Name);
                if ((string)link.TargetPath + "\n" + (string)link.Arguments != e.Original) return false;
                File.Move(e.Name, e.Name + ".disabled");
                return true;
            case Source.LogonTask:
                dynamic scheduler = Com("Schedule.Service");
                scheduler.Connect();
                dynamic task = scheduler.GetFolder(@"\").GetTask(e.Name);
                string body = task.Xml;
                if (body != e.Original || !Same.Equals(TaskTarget(body), e.Exe)) return false;
                task.Enabled = false;
                return true;
            default: return false;
        }
    }
}
