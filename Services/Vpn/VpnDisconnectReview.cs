using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Net;
using System.Runtime.InteropServices;
using System.Security.Principal;
using Microsoft.Win32.SafeHandles;
using Child = NetFix.Services.Vpn.VpnProcessTree.ChildProcess;

namespace NetFix.Services.Vpn;

// Snapshot of the effective session, including previously resolved helper paths.
internal sealed record VpnDisconnectPolicy(VpnAppMode Mode, string[] Names, string[] Paths, string Core);

internal static class VpnDisconnectReview
{
    internal sealed record Item(Child Process, string Family, bool Required);
    internal readonly record struct Identity(int Pid, long Created, string Path);
    internal static Identity Key(Child process) => new(process.Pid, process.Created, process.ImagePath);
    private static readonly StringComparer Ignore = StringComparer.OrdinalIgnoreCase;
    private static readonly string Windows = Environment.GetFolderPath(Environment.SpecialFolder.Windows) + "\\";
    private static readonly string[] ProtectedNames =
        ["nespamfix.exe", "nespamfixvpnrelay.exe", "nespamfixvpnguard.exe", "nespamfixbypass.exe",
         "winws.exe", "winws2.exe", "explorer.exe", "csrss.exe", "winlogon.exe", "dwm.exe",
         "sihost.exe", "taskhostw.exe", "codex-windows-sandbox-service.exe"];

    private static bool Eligible(Child p) =>
        p.Pid != Environment.ProcessId && p.Pid > 4 && VpnApplications.IsLocalExecutable(p.ImagePath) &&
        !p.ImagePath.StartsWith(Windows, StringComparison.OrdinalIgnoreCase) &&
        !ProtectedNames.Contains(p.Name, Ignore) && !VpnProfiles.DirectComponentPaths.Contains(p.ImagePath.Replace('\\','/'), Ignore);

    private static string? Assistant(Child p)
    {
        if (CodexFamily.IsMember(Path.GetFileNameWithoutExtension(p.Name))) return "Codex";
        if (Ignore.Equals(p.Name, "ChatGPT.exe")) return "ChatGPT";
        if (Ignore.Equals(p.Name, "Claude.exe")) return "Claude";
        // Package helpers can outlive their parent. Never match a shared runtime by name alone.
        var path = p.ImagePath;
        if (path.Contains(@"\WindowsApps\OpenAI.Codex_", StringComparison.OrdinalIgnoreCase)) return "Codex";
        if (path.Contains(@"\WindowsApps\OpenAI.ChatGPT-Desktop_", StringComparison.OrdinalIgnoreCase)) return "ChatGPT";
        if (path.Contains(@"\WindowsApps\Claude_", StringComparison.OrdinalIgnoreCase) ||
            path.Contains(@"\WindowsApps\Anthropic.Claude_", StringComparison.OrdinalIgnoreCase)) return "Claude";
        return null;
    }

    internal static Item[] Classify(VpnDisconnectPolicy policy, IReadOnlyList<Child> processes, HashSet<int> network)
    {
        var names = policy.Names.ToHashSet(Ignore);
        var paths = policy.Paths.ToHashSet(Ignore);
        var live = processes.Where(p => Eligible(p) && !Ignore.Equals(p.ImagePath, policy.Core)).ToDictionary(p => p.Pid);
        var output = new List<Item>();
        foreach (var p in live.Values)
        {
            var root = p;
            var assistant = Assistant(p);
            bool matched = names.Contains(p.Name) || paths.Contains(p.ImagePath);
            for (int depth = 0; depth < 64 && live.TryGetValue(root.ParentPid, out var parent) &&
                 parent.Created < root.Created; depth++)
            {
                var folder = VpnProcessTree.GetInstallationFolder(parent.ImagePath);
                if (folder == null || !p.ImagePath.StartsWith(folder, StringComparison.OrdinalIgnoreCase)) break;
                root = parent;
                assistant ??= Assistant(parent);
                matched |= names.Contains(parent.Name) || paths.Contains(parent.ImagePath);
            }
            if (assistant != null && names.Contains(assistant + ".exe")) matched = true;
            if (policy.Mode == VpnAppMode.OnlySelected && !matched ||
                policy.Mode == VpnAppMode.ExceptSelected && matched) continue;
            bool required = policy.Mode == VpnAppMode.OnlySelected || assistant != null;
            if (!required && !network.Contains(p.Pid)) continue;
            output.Add(new(p, assistant ?? Path.GetFileNameWithoutExtension(root.Name), required));
        }
        return output.OrderByDescending(i => i.Required).ThenBy(i => i.Family, Ignore)
            .ThenBy(i => i.Process.Created).ToArray();
    }

    internal static Item[] Read(VpnDisconnectPolicy policy)
    {
        using var self = Process.GetCurrentProcess();
        int session = self.SessionId;
        var live = VpnProcessTree.ReadLiveProcessTree().Where(p => Eligible(p) &&
            ProcessIdToSessionId(p.Pid, out int sid) && sid == session).ToArray();
        HashSet<int> network = policy.Mode == VpnAppMode.OnlySelected ? [] :
            ConnectionAnalysisService.GetRawSocketsForPid(0)
                .Where(s => s.RemotePort > 0 && IPAddress.TryParse(s.RemoteAddress, out var ip) && !IPAddress.IsLoopback(ip)
                    && !ip.Equals(IPAddress.Any) && !ip.Equals(IPAddress.IPv6Any))
                .Select(s => s.ProcessId).ToHashSet();
        return Classify(policy, live, network);
    }

    internal static bool StillRunning(Identity id)
    {
        try
        {
            using var p = Process.GetProcessById(id.Pid);
            return !p.HasExited && p.StartTime.ToUniversalTime().ToFileTimeUtc() == id.Created;
        }
        catch (ArgumentException) { return false; }
        catch (Exception ex) when (ex is Win32Exception or InvalidOperationException or UnauthorizedAccessException)
        { return true; }
    }

    internal static async Task<bool> EndSelectedAsync(Child target)
    {
        if (!Eligible(target) || target.Created <= 0) return false;
        try
        {
            using var self = Process.GetCurrentProcess();
            using var p = Process.GetProcessById(target.Pid);
            // Pin the process object before validation so a recycled PID cannot target another app.
            var handle = p.SafeHandle;
            if (p.HasExited) return true;
            if (p.SessionId != self.SessionId || p.StartTime.ToUniversalTime().ToFileTimeUtc() != target.Created ||
                !Ignore.Equals(p.MainModule?.FileName, target.ImagePath) ||
                !IsProcessCritical(handle, out bool critical) || critical ||
                !OpenProcessToken(handle, 10, out var token)) return false;
            using (token)
            using (var owner = new WindowsIdentity(token.DangerousGetHandle()))
            using (var current = WindowsIdentity.GetCurrent())
                if (owner.User == null || owner.User != current.User) return false;

            p.Kill(entireProcessTree: false);
            using var deadline = new CancellationTokenSource(TimeSpan.FromSeconds(5));
            await p.WaitForExitAsync(deadline.Token).ConfigureAwait(false);
            return p.HasExited;
        }
        catch (ArgumentException) { return false; }
        catch (Exception ex) when (ex is Win32Exception or InvalidOperationException or OperationCanceledException
            or UnauthorizedAccessException or System.Security.SecurityException or NotSupportedException)
        {
            ServiceDebugLog.Write("vpn", $"Не удалось завершить PID {target.Pid} · {ex.GetType().Name}");
            return false;
        }
    }

    [DllImport("kernel32.dll")] private static extern bool ProcessIdToSessionId(int pid, out int session);
    [DllImport("kernel32.dll")] private static extern bool IsProcessCritical(SafeProcessHandle process, out bool critical);
    [DllImport("advapi32.dll")] private static extern bool OpenProcessToken(SafeProcessHandle process, uint access, out SafeAccessTokenHandle token);
}
