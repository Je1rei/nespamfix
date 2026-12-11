using System.Collections;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Net;
using System.Runtime.InteropServices;
using System.Text;

namespace NetFix.Services.Vpn;

internal static class VpnAppRelayPlatform
{
    private const int TcpPort = 34010;
    private const int UdpPort = 34011;
    private const int Tcp = 6;
    private const int Udp = 17;
    private const int Inbound = 1;
    private const int Allow = 1;
    private const int AllProfiles = int.MaxValue;
    private const string FirewallGroup = "Nespamfix VPN process relay";
    private const string FirewallDescription = "Nespamfix supervised local VPN relay";

    internal static Mutex CreateMutex() => new(false, @"Global\NespamfixVpnRelay");

    internal static bool TryAcquire(Mutex mutex)
    {
        try { return mutex.WaitOne(0); }
        catch (AbandonedMutexException) { return true; }
    }

    internal static bool IsWorkerRunning(string path)
    {
        var workers = Process.GetProcessesByName(Path.GetFileNameWithoutExtension(path));
        try
        {
            foreach (var worker in workers)
            {
                try
                {
                    if (!worker.HasExited && string.Equals(worker.MainModule?.FileName, path, StringComparison.OrdinalIgnoreCase))
                        return true;
                }
                catch (InvalidOperationException) when (worker.HasExited) { }
                catch (System.ComponentModel.Win32Exception) { return true; }
            }
            return false;
        }
        finally
        {
            foreach (var worker in workers) worker.Dispose();
        }
    }

    internal static void PrepareFirewall(string workerPath)
    {
        // ProxyBridge's own preflight hashes the module path returned by GetModuleFileNameW.
        var module = new StringBuilder(260);
        uint size = GetModuleFileName(0, module, (uint)module.Capacity);
        if (size == 0 || size >= module.Capacity ||
            !string.Equals(module.ToString(), workerPath, StringComparison.OrdinalIgnoreCase))
            throw new IOException("Unexpected relay module path.");
        using var policy = new FirewallPolicy();
        if ((int)policy.Instance.LocalPolicyModifyState != 0)
            throw new IOException("Firewall policy does not allow local inbound rules.");
        foreach (var definition in Definitions(module.ToString()))
        {
            policy.RemoveOwned(workerPath, definition, strict: true);
            policy.Add(workerPath, definition);
        }
        foreach (var definition in Definitions(module.ToString()))
            if (!policy.Matches(workerPath, definition)) throw new IOException("Could not verify the local firewall rule.");
    }

    internal static void RemoveOwnedFirewallRules(string workerPath)
    {
        using var policy = new FirewallPolicy();
        foreach (var definition in Definitions(workerPath)) policy.RemoveOwned(workerPath, definition, strict: false);
    }

    private sealed record Rule(string Name, int Protocol, int Port);

    private static Rule[] Definitions(string path)
    {
        uint hash = 2166136261;
        foreach (char character in path)
        {
            int asciiLower = character is >= 'A' and <= 'Z' ? character + 32 : character;
            hash = unchecked((hash ^ (uint)asciiLower) * 16777619);
        }
        string name = $"ProxyBridge relay {hash:x8}";
        return [new Rule(name, Tcp, TcpPort), new Rule($"{name} [Nespamfix UDP]", Udp, UdpPort)];
    }

    private sealed class FirewallPolicy : IDisposable
    {
        private readonly object _instance = Activator.CreateInstance(Type.GetTypeFromProgID("HNetCfg.FwPolicy2", true)!)!;
        internal dynamic Instance => _instance;

        private static bool IsOwned(dynamic rule, string workerPath, Rule expected) =>
            string.Equals((string?)rule.Name, expected.Name, StringComparison.OrdinalIgnoreCase) &&
            string.Equals((string?)rule.ApplicationName, workerPath, StringComparison.OrdinalIgnoreCase) &&
            (string?)rule.Grouping == FirewallGroup && (string?)rule.Description == FirewallDescription;

        internal void RemoveOwned(string workerPath, Rule expected, bool strict)
        {
            int count = 0;
            foreach (object rule in (IEnumerable)Instance.Rules)
            {
                try
                {
                    if (!string.Equals((string?)((dynamic)rule).Name, expected.Name, StringComparison.OrdinalIgnoreCase)) continue;
                    if (!IsOwned((dynamic)rule, workerPath, expected))
                    {
                        if (strict) throw new IOException("A firewall rule with the relay name has a different owner.");
                        return;
                    }
                    count++;
                }
                finally { Marshal.ReleaseComObject(rule); }
            }
            if (count > 0) Instance.Rules.Remove(expected.Name);
        }

        internal bool Matches(string workerPath, Rule expected)
        {
            int found = 0;
            foreach (object rule in (IEnumerable)Instance.Rules)
            {
                try
                {
                    dynamic item = rule;
                    if (!string.Equals((string?)item.Name, expected.Name, StringComparison.OrdinalIgnoreCase)) continue;
                    if (!IsOwned(item, workerPath, expected) || !(bool)item.Enabled || (int)item.Direction != Inbound ||
                        (int)item.Action != Allow || (int)item.Protocol != expected.Protocol ||
                        (int)item.Profiles != AllProfiles || (bool)item.EdgeTraversal ||
                        (string?)item.LocalPorts != expected.Port.ToString(CultureInfo.InvariantCulture))
                        return false;
                    found++;
                }
                finally { Marshal.ReleaseComObject(rule); }
            }
            return found == 1;
        }

        internal void Add(string workerPath, Rule expected)
        {
            object rule = Activator.CreateInstance(Type.GetTypeFromProgID("HNetCfg.FWRule", true)!)!;
            try
            {
                dynamic item = rule;
                item.Name = expected.Name;
                item.Grouping = FirewallGroup;
                item.Description = FirewallDescription;
                item.ApplicationName = workerPath;
                item.Protocol = expected.Protocol;
                item.LocalPorts = expected.Port.ToString(CultureInfo.InvariantCulture);
                item.Direction = Inbound;
                item.Action = Allow;
                item.Profiles = AllProfiles;
                item.EdgeTraversal = false;
                item.Enabled = true;
                Instance.Rules.Add(rule);
            }
            finally { Marshal.ReleaseComObject(rule); }
        }

        public void Dispose() => Marshal.ReleaseComObject(_instance);
    }

    internal static bool WaitForRelayPorts()
    {
        var deadline = Stopwatch.StartNew();
        while (deadline.Elapsed < TimeSpan.FromSeconds(5))
        {
            if (OwnsPort(TcpPort, true) && OwnsPort(UdpPort, false)) return true;
            Thread.Sleep(100);
        }
        return false;
    }

    private static bool OwnsPort(int port, bool tcp)
    {
        const uint ipv4 = 2;
        const uint insufficientBuffer = 122;
        const uint ownerPidListener = 3;
        const uint ownerPidUdp = 1;
        uint Query(nint output, ref uint size) => tcp
            ? GetExtendedTcpTable(output, ref size, false, ipv4, ownerPidListener, 0)
            : GetExtendedUdpTable(output, ref size, false, ipv4, ownerPidUdp, 0);

        uint size = 0;
        if (Query(0, ref size) != insufficientBuffer || size is < 4 or > 16 * 1024 * 1024) return false;
        uint capacity = size;
        nint buffer = Marshal.AllocHGlobal((int)size);
        try
        {
            if (Query(buffer, ref size) != 0) return false;
            int count = Marshal.ReadInt32(buffer);
            int columns = tcp ? 6 : 3;
            int stride = columns * sizeof(uint);
            if (count < 0 || (uint)count > (capacity - 4) / stride) return false;
            for (int i = 0; i < count; i++)
            {
                nint row = buffer + 4 + i * stride;
                int owner = Marshal.ReadInt32(row, (columns - 1) * sizeof(uint));
                int networkPort = Marshal.ReadInt32(row, (tcp ? 2 : 1) * sizeof(uint));
                if (owner == Environment.ProcessId && (ushort)IPAddress.NetworkToHostOrder((short)networkPort) == port)
                    return true;
            }
            return false;
        }
        finally { Marshal.FreeHGlobal(buffer); }
    }

    [DllImport("kernel32.dll", EntryPoint = "GetModuleFileNameW", CharSet = CharSet.Unicode, ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    private static extern uint GetModuleFileName(nint module, StringBuilder path, uint size);

    [DllImport("iphlpapi.dll", ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    private static extern uint GetExtendedTcpTable(nint output, ref uint size, bool sort, uint af, uint tableClass, uint reserved);

    [DllImport("iphlpapi.dll", ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    private static extern uint GetExtendedUdpTable(nint output, ref uint size, bool sort, uint af, uint tableClass, uint reserved);
}
