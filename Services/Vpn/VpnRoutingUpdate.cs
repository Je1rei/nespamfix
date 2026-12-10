using System.Diagnostics;
using System.IO;
using System.Security.AccessControl;
using System.Security.Principal;
using System.Text;
using System.Text.Json.Nodes;

namespace NetFix.Services.Vpn;

internal sealed class VpnRoutingUpdate : IDisposable
{
    private const string SocketName = "route.sock";
    private readonly string _directory;
    private readonly string _endpoint;
    private readonly string _corePath;
    private readonly string? _assets;

    private VpnRoutingUpdate(string directory, string endpoint, string corePath, string? assets)
    {
        _directory = directory;
        _endpoint = endpoint;
        _corePath = corePath;
        _assets = assets;
    }

    public static VpnRoutingUpdate Create(string corePath, string? assets)
    {
        // The Xray management API has no built-in authentication. Keep its only endpoint in an
        // administrator-owned directory, so a standard process cannot reuse the elevated client.
        var programData = Environment.GetFolderPath(Environment.SpecialFolder.CommonApplicationData);
        var volume = Path.GetPathRoot(programData);
        if (volume is not { Length: 3 } || volume[1] != ':')
            throw new IOException("Для обновления маршрутов требуется локальная папка ProgramData.");

        var directory = Path.Combine(programData, $"Nespamfix-{Guid.NewGuid():N}");
        var endpoint = Path.Combine(directory, SocketName)[2..].Replace('\\', '/');
        if (Encoding.UTF8.GetByteCount(endpoint) >= 108)
            throw new IOException("Путь к локальному сокету Xray слишком длинный.");

        var admins = new SecurityIdentifier(WellKnownSidType.BuiltinAdministratorsSid, null);
        var system = new SecurityIdentifier(WellKnownSidType.LocalSystemSid, null);
        var permissions = new DirectorySecurity();
        permissions.SetOwner(admins);
        permissions.SetAccessRuleProtection(isProtected: true, preserveInheritance: false);
        const InheritanceFlags inheritance = InheritanceFlags.ContainerInherit | InheritanceFlags.ObjectInherit;
        permissions.AddAccessRule(new FileSystemAccessRule(admins, FileSystemRights.FullControl,
            inheritance, PropagationFlags.None, AccessControlType.Allow));
        permissions.AddAccessRule(new FileSystemAccessRule(system, FileSystemRights.FullControl,
            inheritance, PropagationFlags.None, AccessControlType.Allow));
        var privateDirectory = permissions.CreateDirectory(directory);

        // CreateDirectory can return an existing directory. Validate the actual ACL before
        // Xray creates a socket that inherits access, and reject filesystem redirects.
        var actual = privateDirectory.GetAccessControl(AccessControlSections.Owner | AccessControlSections.Access);
        var rules = actual.GetAccessRules(includeExplicit: true, includeInherited: true, typeof(SecurityIdentifier))
            .Cast<FileSystemAccessRule>().ToArray();
        if ((privateDirectory.Attributes & FileAttributes.ReparsePoint) != 0 ||
            !actual.AreAccessRulesProtected || !admins.Equals(actual.GetOwner(typeof(SecurityIdentifier))) ||
            rules.Length != 2 || !HasFullAccess(admins) || !HasFullAccess(system))
            throw new IOException("Не удалось защитить локальный сокет управления Xray.");

        return new VpnRoutingUpdate(directory, endpoint, corePath, assets);

        bool HasFullAccess(SecurityIdentifier sid) => rules.Any(rule => sid.Equals(rule.IdentityReference) &&
            rule.AccessControlType == AccessControlType.Allow && rule.FileSystemRights == FileSystemRights.FullControl &&
            rule.InheritanceFlags == inheritance && rule.PropagationFlags == PropagationFlags.None);
    }

    public void Configure(JsonObject configuration)
    {
        configuration["api"] = new JsonObject
        {
            ["tag"] = "nespamfix-routing",
            ["listen"] = _endpoint,
            ["services"] = new JsonArray("RoutingService"),
        };
    }

    public void ConfigureProcess(ProcessStartInfo start)
    {
        // Xray understands a leading slash as a Unix socket. Windows resolves this path
        // relative to the current drive, so the server and CLI must use this directory.
        start.WorkingDirectory = _directory;
        if (_assets is not null) start.Environment["XRAY_LOCATION_ASSET"] = _assets;
    }

    public async Task ReplaceAsync(JsonNode routing, CancellationToken token)
    {
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
        timeout.CancelAfter(TimeSpan.FromSeconds(5));

        var start = new ProcessStartInfo(_corePath)
        {
            UseShellExecute = false,
            CreateNoWindow = true,
            RedirectStandardInput = true,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            StandardInputEncoding = new UTF8Encoding(encoderShouldEmitUTF8Identifier: false),
            // With no -append argument, Xray prepares and swaps the full ordered table atomically.
            ArgumentList = { "api", "adrules", "--server=unix:" + _endpoint, "--timeout=3", "stdin:" },
        };
        ConfigureProcess(start);
        using var process = Process.Start(start) ?? throw new IOException("Не удалось запустить обновление маршрутов Xray.");
        try
        {
            var stdout = process.StandardOutput.ReadToEndAsync(timeout.Token);
            var stderr = process.StandardError.ReadToEndAsync(timeout.Token);
            var update = new JsonObject { ["routing"] = routing.DeepClone() };
            await process.StandardInput.WriteAsync(update.ToJsonString().AsMemory(), timeout.Token);
            process.StandardInput.Close();
            await process.WaitForExitAsync(timeout.Token);
            await Task.WhenAll(stdout, stderr);
            if (process.ExitCode != 0)
                throw new IOException("Xray не принял обновление маршрутов.");
        }
        catch (OperationCanceledException) when (!token.IsCancellationRequested)
        {
            throw new IOException("Истекло время обновления маршрутов Xray.");
        }
        finally
        {
            if (!process.HasExited)
            {
                try { process.Kill(); }
                catch (InvalidOperationException) { }
            }
        }
    }

    public void Dispose()
    {
        try
        {
            File.Delete(Path.Combine(_directory, SocketName));
            Directory.Delete(_directory);
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            ServiceDebugLog.Write("vpn", "Не удалось удалить временный сокет маршрутизации Xray.");
        }
    }
}
