using System.IO;
using System.IO.Compression;
using System.Security.AccessControl;
using System.Security.Principal;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;

namespace NetFix.Services;

internal sealed record EditionPackage(string Id, string Version, string TreeHash, DateTimeOffset Created)
{
    // Rust updates replace only the verified client. Id always identifies
    // the original migration and its unmodified Classic snapshot.
    public string? ClientId { get; init; }
    internal const string Executable = "NespamfixRust.exe";
    internal const string Contract = "classic-bridge-v1.json";
    private const long ExpandedLimit = 1024L * 1024 * 1024;

    internal static string SafeName(string name)
    {
        if (string.IsNullOrEmpty(name) || name.Length > 240 || name.Split('/').Any(p =>
            p.Length == 0 || p.EndsWith(' ') || p.EndsWith('.') || p.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0 ||
            IsDevice(p.Split('.')[0].TrimEnd().ToUpperInvariant())))
            throw new InvalidDataException("Недопустимый путь в пакете переноса.");
        return name;

        static bool IsDevice(string name) => name is "CON" or "NUL" or "AUX" or "PRN" or "CONIN$" or "CONOUT$" ||
            name is ['C','O','M', >= '0' and <= '9'] or ['L','P','T', >= '0' and <= '9'];
    }

    internal string Folder(string root) => Guid.TryParseExact(Id, "N", out _) ? Path.Combine(root, Id)
        : throw new InvalidDataException("Неизвестный каталог перехода.");

    internal string Verify(string root)
    {
        string client = Path.Combine((this with { Id = ClientId ?? Id }).Folder(root), "client");
        if (!UpdateService.TryRustTag("v" + Version, out _) || TreeHash != Fingerprint(client))
            throw new InvalidDataException("Файлы Rust изменились. Запуск остановлен.");
        return Path.Combine(client, Executable);
    }

    private static string Fingerprint(string client)
    {
        using var hash = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
        foreach (var path in UpdateInstaller.EnumeratePlainFiles(client).Order(StringComparer.Ordinal))
        {
            hash.AppendData(Encoding.UTF8.GetBytes(Path.GetRelativePath(client, path) + "\0"));
            using var input = File.OpenRead(path);
            hash.AppendData(SHA256.HashData(input));
        }
        return Convert.ToHexString(hash.GetHashAndReset());
    }

    internal static EditionPackage Install(string root, UpdateService.ReleaseCheck offer,
        UpdateService.VerifiedDownload download, CancellationToken token)
    {
        if (!UpdateService.TryRustTag("v" + offer.Version, out _) || offer.Asset is not { } asset ||
            asset.Name != $"Nespamfix-{offer.Version}-win-x64.zip")
            throw new InvalidDataException("Пакет другой редакции.");
        UpdateInstaller.EnsurePlainPath(root);
        using var stream = File.OpenRead(download.Path);
        if (stream.Length != asset.Size || !CryptographicOperations.FixedTimeEquals(SHA256.HashData(stream), asset.Sha256))
            throw new InvalidDataException("Изменился архив Rust. Повторите проверку.");
        stream.Position = 0;
        using var zip = new ZipArchive(stream, ZipArchiveMode.Read);
        var id = Guid.NewGuid().ToString("N");
        string folder = Path.Combine(root, id);
        if (Directory.Exists(folder)) throw new IOException("Каталог перехода занят.");
        // Unlike a portable executable this session also holds private profile files.
        // Set the DACL at creation, before writing any user data.
        var security = new DirectorySecurity();
        security.SetAccessRuleProtection(true, false);
        foreach (var sid in new[] { WindowsIdentity.GetCurrent().User!,
            new SecurityIdentifier(WellKnownSidType.LocalSystemSid, null) })
            security.AddAccessRule(new FileSystemAccessRule(sid, FileSystemRights.FullControl,
                InheritanceFlags.ContainerInherit | InheritanceFlags.ObjectInherit, PropagationFlags.None, AccessControlType.Allow));
        Directory.CreateDirectory(root);
        new DirectoryInfo(folder).Create(security);
        string client = Directory.CreateDirectory(Path.Combine(folder, "client")).FullName;
        try
        {
            string prefix = Path.GetFileNameWithoutExtension(asset.Name) + "/";
            if (zip.Entries.Count > 8192) throw new InvalidDataException("В архиве слишком много файлов.");
            long size = 0;
            var files = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            foreach (var entry in zip.Entries)
            {
                token.ThrowIfCancellationRequested();
                if (!entry.FullName.StartsWith(prefix, StringComparison.Ordinal) ||
                    (entry.ExternalAttributes & (int)FileAttributes.ReparsePoint) != 0 ||
                    (entry.ExternalAttributes & 0xF0000000) == 0xA0000000)
                    throw new InvalidDataException("Недопустимая структура архива Rust.");
                if (entry.FullName.EndsWith('/')) continue;
                string relative = SafeName(entry.FullName[prefix.Length..]);
                if (!files.Add(relative) || entry.Length > ExpandedLimit - size ||
                    (relative == Contract && entry.Length > 4096))
                    throw new InvalidDataException("Повторяющийся или слишком большой файл.");
                size += entry.Length;
                string path = Path.Combine(client, relative);
                Directory.CreateDirectory(Path.GetDirectoryName(path)!);
                entry.ExtractToFile(path);
            }
            if (!files.Contains(Executable) || !files.Contains(Contract))
                throw new InvalidDataException("В пакете нет клиента с поддержкой возврата в классическую версию.");
            using var manifest = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(client, Contract)));
            var info = manifest.RootElement;
            if (info.GetProperty("protocol").GetInt32() != 1 || info.GetProperty("tag").GetString() != "v" + offer.Version ||
                info.GetProperty("returnToClassic").ValueKind != JsonValueKind.True)
                throw new InvalidDataException("Сборка Rust не подтверждает совместимый перенос в обе стороны.");
            token.ThrowIfCancellationRequested();
            return new(id, offer.Version, Fingerprint(client), DateTimeOffset.Now);
        }
        catch
        {
            Directory.Delete(folder, recursive: true);
            throw;
        }
    }
}
