using System.Diagnostics;
using System.IO;
using System.Security.Cryptography;
using System.Security.Principal;
using System.Text;
using System.Text.Json;

namespace NetFix.Services;

// Keep Classic as the existing entry point for shortcuts and the logon task.
// Only a GitHub-verified, sealed package in Program Files can become active.
internal sealed class EditionBridge(string root, string host, EditionProfile profile)
{
    internal static EditionBridge Installed()
    {
        using var identity = WindowsIdentity.GetCurrent();
        var sid = identity.User?.Value ?? throw new InvalidOperationException("Не определена учётная запись Windows.");
        var exe = Environment.ProcessPath ?? throw new IOException("Не найден файл Nespamfix.");
        string key = Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(sid + "|" + exe.ToUpperInvariant())));
        var folder = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles),
            "Nespamfix Editions", key[..32]);
        return new(folder, exe, EditionProfile.Classic);
    }

    private string Marker => Path.Combine(root, "active.json");
    internal bool IsActive => File.Exists(Marker);
    private static string Snapshot(string folder) => Path.Combine(folder, "classic.dat");

    internal EditionPackage Read()
    {
        UpdateInstaller.EnsurePlainPath(root);
        var file = new FileInfo(Marker);
        if (!file.Exists || file.Length > 4096 || file.LinkTarget != null)
            throw new InvalidDataException("Сведения о выбранной версии повреждены.");
        var package = JsonSerializer.Deserialize<EditionPackage>(File.ReadAllBytes(Marker))
            ?? throw new InvalidDataException("Не удалось прочитать сведения о выбранной версии.");
        UpdateInstaller.EnsurePlainPath(package.Folder(root));
        return package;
    }

    internal async Task ActivateAsync(UpdateService.ReleaseCheck offer, UpdateService.VerifiedDownload download,
        IEnumerable<string> names, string[] running, CancellationToken token)
    {
        if (IsActive) throw new InvalidOperationException("Сначала вернитесь к классической версии.");
        var package = EditionPackage.Install(root, offer, download, token);
        var folder = package.Folder(root);
        try
        {
            EditionProfile.Save(Snapshot(folder), profile.Capture(package.Id, names) with { Running = running });
            await StartAsync(package, "import", null, token).ConfigureAwait(false);
        }
        catch
        {
            // A failed import never owns the profile, startup task or network.
            if (!IsActive) TryDiscard(folder);
            throw;
        }
    }

    private static void TryDiscard(string folder)
    {
        try
        {
            // Only our unique failed staging directory, never an old installation.
            _ = UpdateInstaller.EnumeratePlainFiles(folder).Count();
            Directory.Delete(folder, recursive: true);
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { }
    }

    internal async Task LaunchAsync(string? action, CancellationToken token)
    {
        var package = Read();
        profile.Recover(package.Folder(root), package.Id);
        await StartAsync(package, "run", action, token).ConfigureAwait(false);
    }

    internal async Task UpdateRustAsync(UpdateService.ReleaseCheck offer, UpdateService.VerifiedDownload download, CancellationToken token)
    {
        var active = Read();
        if (!UpdateService.TryRustTag("v" + active.Version, out var current) ||
            !UpdateService.TryRustTag("v" + offer.Version, out var next) || next <= current)
            throw new InvalidOperationException("Сборка не новее установленной версии Rust.");
        profile.Recover(active.Folder(root), active.Id);
        var install = EditionPackage.Install(root, offer, download, token);
        var replacement = active with { ClientId = install.Id, Version = install.Version, TreeHash = install.TreeHash };
        try { await StartAsync(replacement, "update", null, token).ConfigureAwait(false); }
        catch
        {
            if (Read().ClientId != install.Id) TryDiscard(install.Folder(root));
            throw;
        }
    }

    private static string Digest(string file)
    {
        using var stream = File.OpenRead(file);
        return Convert.ToHexString(SHA256.HashData(stream));
    }

    private Process Start(EditionPackage package, string command, string nonce, string? action = null)
    {
        string exe = package.Verify(root);
        var info = new ProcessStartInfo(exe)
        {
            UseShellExecute = false, WorkingDirectory = Path.GetDirectoryName(exe)!,
            RedirectStandardInput = true, RedirectStandardOutput = true, CreateNoWindow = true
        };
        foreach (string arg in new[] { $"--classic-{command}-v1", host, package.Folder(root),
            package.Id, nonce, Environment.ProcessId.ToString(System.Globalization.CultureInfo.InvariantCulture) })
            info.ArgumentList.Add(arg);
        if (action is "--startup" or "--vpn") info.ArgumentList.Add(action);
        // The child checks the OS parent and this per-call binding independently.
        var ticket = Path.Combine(package.Folder(root), $"request-{nonce}.json");
        EditionProfile.WriteAtomic(ticket, JsonSerializer.SerializeToUtf8Bytes(new {
            Host = host, Pid = Environment.ProcessId, Nonce = nonce, Command = command,
            package.Id, ClientId = package.ClientId ?? package.Id, package.Version, Action = action
        }));
        try { return Process.Start(info) ?? throw new IOException("Не удалось запустить Rust."); }
        catch { File.Delete(ticket); throw; }
    }

    private async Task StartAsync(EditionPackage package, string command, string? action, CancellationToken token)
    {
        string nonce = Guid.NewGuid().ToString("N");
        string digest = command == "import" ? Digest(Snapshot(package.Folder(root))) : "-";
        using var child = Start(package, command, nonce, action);
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
        timeout.CancelAfter(TimeSpan.FromSeconds(60));
        try
        {
            string? reply = await child.StandardOutput.ReadLineAsync(timeout.Token).ConfigureAwait(false);
            if (command == "run" && reply == $"FORWARDED {nonce}") return;
            if (reply != $"READY {nonce} {digest}" || child.HasExited)
                throw new InvalidDataException("Rust не подтвердил перенос профиля и возможность возврата.");
            token.ThrowIfCancellationRequested();
            await child.StandardInput.WriteLineAsync($"COMMIT {nonce}".AsMemory(), timeout.Token).ConfigureAwait(false);
            if (await child.StandardOutput.ReadLineAsync(timeout.Token).ConfigureAwait(false) != $"ACCEPTED {nonce}" ||
                child.HasExited) throw new IOException("Rust не подтвердил запуск.");
            // The peer waits for the host to exit AND this atomic commit.
            // A crash before ACCEPTED leaves the previous edition selected.
            if (command is "import" or "update")
                EditionProfile.WriteAtomic(Marker, JsonSerializer.SerializeToUtf8Bytes(package));
        }
        finally
        {
            // EOF before COMMIT tells the peer to discard its tentative profile.
            try { child.StandardInput.Close(); } catch (IOException) { }
            DeleteTicket(package, nonce);
        }
    }

    private void DeleteTicket(EditionPackage package, string nonce)
    {
        try { File.Delete(Path.Combine(package.Folder(root), $"request-{nonce}.json")); }
        catch (IOException) { }
        catch (UnauthorizedAccessException) { }
    }

    internal async Task ReturnAsync(CancellationToken token)
    {
        var package = Read();
        string folder = package.Folder(root);
        profile.Recover(folder, package.Id);
        var before = EditionProfile.Load(Snapshot(folder), package.Id);
        string nonce = Guid.NewGuid().ToString("N");
        using var child = Start(package, "export", nonce);
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
        timeout.CancelAfter(TimeSpan.FromSeconds(60));
        string result = Path.Combine(folder, $"return-{nonce}.dat");
        string? reply;
        try
        {
            reply = await child.StandardOutput.ReadLineAsync(timeout.Token).ConfigureAwait(false);
            await child.WaitForExitAsync(timeout.Token).ConfigureAwait(false);
        }
        finally { DeleteTicket(package, nonce); }
        if (child.ExitCode != 0 || !File.Exists(result) || reply != $"EXPORTED {nonce} {Digest(result)}")
            throw new IOException("Rust не подтвердил сохранение изменений. Профиль оставлен без изменений.");
        var patch = EditionProfile.Load(result, nonce);
        try
        {
            profile.Apply(folder, before, patch);
            File.Move(Marker, Path.Combine(folder, "returned.json"));
        }
        catch
        {
            profile.Recover(folder, package.Id);
            throw;
        }
    }

    internal void RecoverClassic()
    {
        // Classic files remain untouched during the entire Rust session.
        // Never overwrite them with a stale copy or erase a newer Rust profile.
        var package = Read();
        string folder = package.Folder(root);
        profile.Recover(folder, package.Id);
        File.Move(Marker, Path.Combine(folder, "recovery.json"));
    }
}
