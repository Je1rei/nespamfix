using System.IO;
using System.Security.Cryptography;
using System.Text.Json;
using System.Text.Json.Nodes;
using NetFix.Services.Vpn;

namespace NetFix.Services;

// The bridge works on an encrypted snapshot, never a live profile directory.
// File keys are the existing export vocabulary plus the opaque DPAPI VPN file.
internal sealed class EditionProfile(Func<string, string?> resolve)
{
    internal const string Settings = "appdata/settings.json";
    internal const string Vpn = "appdata/Vpn/profiles.dpapi";
    private const int MaxBytes = 128 * 1024 * 1024;
    private static readonly ExportPart[] Parts = Enum.GetValues<ExportPart>();
    internal static EditionProfile Classic { get; } = new(name => name == Vpn
        ? Path.Combine(ForkIdentity.DataRoot, "Vpn", "profiles.dpapi")
        : AppDataExportService.ResolveTarget(name, Parts, out _, out _));

    internal sealed record Data(int Protocol, string Id, Dictionary<string, byte[]> Files, string[] Removed)
    {
        public string ClassicVersion { get; init; } = AppVersion.Current;
        public string[] Running { get; init; } = [];
    }
    internal static IEnumerable<string> Keys()
    {
        foreach (var part in Parts)
            foreach (var (_, name) in AppDataExportService.CollectFiles(part, strict: true))
                yield return name;
        if (File.Exists(Classic.Target(Vpn))) yield return Vpn;
    }

    private string Target(string key)
    {
        EditionPackage.SafeName(key);
        if (key.StartsWith("zapret/", StringComparison.Ordinal) &&
            !key.StartsWith("zapret/v1/", StringComparison.Ordinal) && !key.StartsWith("zapret/v2/", StringComparison.Ordinal))
            throw new InvalidDataException("Неизвестная версия Zapret.");
        string file = resolve(key) ?? throw new InvalidDataException("Недопустимый файл профиля.");
        UpdateInstaller.EnsurePlainPath(Path.GetDirectoryName(file)!);
        if (new FileInfo(file).LinkTarget != null || Directory.Exists(file))
            throw new InvalidDataException("Файл профиля перенаправлен.");
        return file;
    }

    internal static void WriteAtomic(string file, byte[] bytes)
    {
        Directory.CreateDirectory(Path.GetDirectoryName(file)!);
        var temp = file + "." + Guid.NewGuid().ToString("N") + ".tmp";
        try
        {
            using (var stream = new FileStream(temp, FileMode.CreateNew, FileAccess.Write, FileShare.None))
            {
                stream.Write(bytes);
                stream.Flush(flushToDisk: true);
            }
            File.Move(temp, file, overwrite: true);
        }
        finally { File.Delete(temp); }
    }

    internal static void Save(string path, Data data)
    {
        byte[] plain = JsonSerializer.SerializeToUtf8Bytes(data);
        try
        {
            if (plain.Length > MaxBytes * 2) throw new InvalidDataException("Слишком большой профиль.");
            WriteAtomic(path, ProtectedData.Protect(plain, null, DataProtectionScope.CurrentUser));
        }
        finally { CryptographicOperations.ZeroMemory(plain); }
    }

    internal static Data Load(string path, string id)
    {
        var info = new FileInfo(path);
        if (!info.Exists || info.LinkTarget != null || info.Length is <= 0 or > MaxBytes * 2 + 4096)
            throw new InvalidDataException("Файл переноса отсутствует или повреждён.");
        var plain = ProtectedData.Unprotect(File.ReadAllBytes(path), null, DataProtectionScope.CurrentUser);
        try
        {
            var data = JsonSerializer.Deserialize<Data>(plain);
            if (data is not { Protocol: 1, Files: not null, Removed: not null } || data.Id != id ||
                data.Files.Count + data.Removed.Length > 16384 ||
                data.Files.Values.Any(v => v == null) || data.Files.Values.Sum(v => (long)v.Length) > MaxBytes)
                throw new InvalidDataException("Ответ относится к другой операции переноса или повреждён.");
            return data;
        }
        finally { CryptographicOperations.ZeroMemory(plain); }
    }

    internal Data Capture(string id, IEnumerable<string> names)
    {
        var files = new Dictionary<string, byte[]>(StringComparer.OrdinalIgnoreCase);
        long total = 0;
        foreach (var name in names)
        {
            var path = Target(name);
            using var input = File.OpenRead(path);
            if (files.Count >= 16384 || (total += input.Length) > MaxBytes)
                throw new InvalidDataException("Профиль больше 128 МБ или содержит слишком много файлов. Перенос отменён.");
            byte[] data = new byte[input.Length];
            input.ReadExactly(data);
            files.Add(name, data);
        }
        if (!files.ContainsKey(Settings)) throw new InvalidDataException("Не найден файл настроек Nespamfix.");
        ValidateSettings(files);
        return new(1, id, files, []);
    }

    private static void ValidateSettings(Dictionary<string, byte[]> files)
    {
        if (files.TryGetValue(Settings, out var settings) && !SettingsService.ValidProfile(settings))
            throw new InvalidDataException("Не удалось прочитать настройки.");
        if (!files.TryGetValue(Vpn, out var cipher)) return;
        byte[] plain = ProtectedData.Unprotect(cipher, null, DataProtectionScope.CurrentUser);
        try
        {
            var vpn = JsonSerializer.Deserialize<VpnOptions>(plain);
            if (vpn is not { ActiveServer: not null, Applications: not null, Subscriptions: not null,
                Direct: not null, Proxy: not null, Block: not null, ApplicationFiles: not null } ||
                !Enum.IsDefined(vpn.AppMode) || !Enum.IsDefined(vpn.DnsProvider) ||
                vpn.Subscriptions.Any(s => s?.Servers == null) || vpn.Applications.Any(string.IsNullOrWhiteSpace))
                throw new InvalidDataException("Не удалось прочитать профиль VPN.");
        }
        finally { CryptographicOperations.ZeroMemory(plain); }
    }

    // The Rust exporter sends only changed entries. Absence never means deletion.
    // Unknown top-level Classic fields survive partial settings written by a newer client.
    internal void Apply(string directory, Data original, Data patch)
    {
        string undo = Path.Combine(directory, "undo.dat");
        if (File.Exists(undo)) throw new IOException("Сначала завершите восстановление настроек.");
        var changed = new Dictionary<string, byte[]>();
        var newFiles = new List<string>();
        var paths = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        foreach (string key in patch.Files.Keys.Concat(patch.Removed))
        {
            string target = Target(key);
            if (!paths.Add(target)) throw new InvalidDataException("Повторяющийся файл профиля.");
            if (!patch.Files.ContainsKey(key) && (key is Settings or Vpn or "appdata/.onboarded" || !original.Files.ContainsKey(key)))
                throw new InvalidDataException("Нельзя удалить этот файл профиля при возврате.");
            if (original.Files.TryGetValue(key, out var before))
            {
                if (!File.Exists(target) || new FileInfo(target).Length != before.Length ||
                    !File.ReadAllBytes(target).AsSpan().SequenceEqual(before)) throw Conflict();
                changed.Add(key, before);
            }
            else
            {
                if (File.Exists(target)) throw Conflict();
                newFiles.Add(key);
            }
        }
        if (patch.Files.TryGetValue(Settings, out var settings))
        {
            var merged = JsonNode.Parse(original.Files[Settings])!.AsObject();
            foreach (var (key, value) in JsonNode.Parse(settings)!.AsObject())
                merged[key] = value?.DeepClone();
            patch.Files[Settings] = JsonSerializer.SerializeToUtf8Bytes(merged);
        }
        ValidateSettings(patch.Files);
        Save(undo, new Data(1, original.Id, changed, newFiles.ToArray()));
        // The caller commits by atomically retiring the active marker. Until then
        // every write can be undone after an exception or an interrupted process.
        WriteChanges(patch);

        static IOException Conflict() => new("Настройки изменились в обеих версиях. Возврат остановлен, чтобы сохранить изменения.");
    }

    internal void Recover(string directory, string id)
    {
        string path = Path.Combine(directory, "undo.dat");
        if (!File.Exists(path)) return;
        WriteChanges(Load(path, id));
        File.Delete(path);
    }

    private void WriteChanges(Data data)
    {
        foreach (var (name, bytes) in data.Files)
        {
            string path = Target(name);
            // A locked file can have rejected the initial replacement. Do not
            // let that same lock prevent rollback of the other files.
            if (File.Exists(path) && new FileInfo(path).Length == bytes.Length &&
                File.ReadAllBytes(path).AsSpan().SequenceEqual(bytes)) continue;
            WriteAtomic(path, bytes);
        }
        foreach (string name in data.Removed) File.Delete(Target(name));
    }
}
