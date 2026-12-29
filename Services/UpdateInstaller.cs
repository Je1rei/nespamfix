using System.Diagnostics;
using System.IO;
using System.IO.Compression;
using System.Security.Cryptography;

namespace NetFix.Services;

internal static class UpdateInstaller
{
    internal const string WorkerArgument = "--apply-verified-update";
    internal const string ResumeVpnArgument = "--update-resume-vpn";
    internal const string ResumeZapretArgument = "--update-resume-zapret";
    private const string WorkPrefix = "NespamfixUpdate-";
    private const long ExpandedLimit = 1024L * 1024 * 1024;
    private static readonly string ProgramFiles = Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles);

    internal static async Task<string> StageAsync(UpdateService.VerifiedDownload download, CancellationToken token)
    {
        var current = Environment.ProcessPath ?? throw new IOException("Не найден путь текущего приложения.");
        var install = Path.GetDirectoryName(current)!;
        EnsurePlainPath(install);
        EnsurePlainPath(ProgramFiles);
        var work = Directory.CreateDirectory(Path.Combine(ProgramFiles, WorkPrefix + Guid.NewGuid().ToString("N"))).FullName;
        try
        {
            await using var stream = new FileStream(download.Path, FileMode.Open, FileAccess.Read, FileShare.Read,
                bufferSize: 65536, useAsync: true);
            if (!CryptographicOperations.FixedTimeEquals(await SHA256.HashDataAsync(stream, token), download.Sha256))
                throw new InvalidDataException("Скачанный архив изменился после проверки SHA-256.");
            stream.Position = 0;
            var incoming = Directory.CreateDirectory(Path.Combine(work, "incoming")).FullName;
            using var zip = new ZipArchive(stream, ZipArchiveMode.Read);
            string prefix = Path.GetFileNameWithoutExtension(download.Path) + "/";
            var names = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            long expanded = 0;
            foreach (var entry in zip.Entries)
            {
                token.ThrowIfCancellationRequested();
                string name = entry.FullName;
                if (name.EndsWith('/')) continue;
                if (!name.StartsWith(prefix, StringComparison.Ordinal) || (entry.ExternalAttributes & 0xF0000000) == 0xA0000000)
                    throw new InvalidDataException("Недопустимый формат ZIP обновления.");
                string relative = name[prefix.Length..];
                if (!IsPackagedPath(relative) || !names.Add(relative) || entry.Length > ExpandedLimit - expanded)
                    throw new InvalidDataException("В архиве обновления есть недопустимые или повторяющиеся файлы.");
                expanded += entry.Length;
                string path = Path.Combine(incoming, relative);
                Directory.CreateDirectory(Path.GetDirectoryName(path)!);
                await using var source = entry.Open();
                await using var file = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.None);
                await source.CopyToAsync(file, token);
            }

            foreach (var required in new[] { "Nespamfix.exe", "Nespamfix.dll", "Nespamfix.deps.json",
                "Nespamfix.runtimeconfig.json", "Vpn/NespamfixVpnGuard.exe", "Vpn/Xray/xray.exe" })
                if (!names.Contains(required)) throw new InvalidDataException("В архиве обновления отсутствует обязательный файл.");

            if (!App.TryReadPackagedVersion(Path.Combine(incoming, "Nespamfix.exe"), out var version) ||
                !string.Equals(prefix, $"Nespamfix-{version}-win-x64/", StringComparison.Ordinal) ||
                !AppVersion.ReleaseVersion.TryParse(AppVersion.Current, out var currentVersion) ||
                version.CompareTo(currentVersion) <= 0)
                throw new InvalidDataException("Версия программы в ZIP не подходит для обновления.");

            foreach (var name in new[] { "Nespamfix.exe", "Nespamfix.dll", "Nespamfix.deps.json",
                "Nespamfix.runtimeconfig.json", "DiscordRPC.dll", "Newtonsoft.Json.dll" })
                File.Copy(Path.Combine(install, name), Path.Combine(work, name));

            return work;
        }
        catch
        {
            DeleteWork(work);
            throw;
        }
    }

    internal static async Task StartAsync(Process worker, string work, bool resumeVpn, bool resumeZapret)
    {
        using var parent = Process.GetCurrentProcess();
        var start = new ProcessStartInfo(Path.Combine(work, "Nespamfix.exe"))
        {
            UseShellExecute = false,
            WorkingDirectory = work,
            CreateNoWindow = true,
        };
        start.ArgumentList.Add(WorkerArgument);
        start.ArgumentList.Add(parent.Id.ToString(System.Globalization.CultureInfo.InvariantCulture));
        start.ArgumentList.Add(parent.StartTime.ToUniversalTime().Ticks.ToString(System.Globalization.CultureInfo.InvariantCulture));
        start.ArgumentList.Add(Environment.ProcessPath!);
        if (resumeVpn) start.ArgumentList.Add(ResumeVpnArgument);
        if (resumeZapret) start.ArgumentList.Add(ResumeZapretArgument);
        worker.StartInfo = start;
        if (!worker.Start()) throw new IOException("Не удалось запустить установщик обновления.");
        var deadline = Stopwatch.StartNew();
        var ready = Path.Combine(work, "ready");
        while (!File.Exists(ready))
        {
            if (worker.HasExited)
                throw new IOException($"Установщик завершился до начала установки (код {worker.ExitCode}).");
            if (deadline.Elapsed > TimeSpan.FromSeconds(60))
                throw new IOException("Установщик не подтвердил готовность за 60 секунд.");
            await Task.Delay(100);
        }
    }

    internal static int RunWorker(string[] args)
    {
        string work = AppContext.BaseDirectory.TrimEnd(Path.DirectorySeparatorChar);
        var changed = new List<(string Target, string? Backup)>();
        bool parentExited = false;
        string? executable = null;
        try
        {
            if (!IsWorkDirectory(work) || args.Length < 4 || !int.TryParse(args[1], out int pid) ||
                !long.TryParse(args[2], out long started))
                throw new InvalidDataException("Недопустимый запуск установщика.");
            EnsurePlainPath(work);
            using var parent = Process.GetProcessById(pid);
            var expected = Path.GetFullPath(args[3]);
            if (parent.StartTime.ToUniversalTime().Ticks != started ||
                !string.Equals(parent.MainModule?.FileName, expected, StringComparison.OrdinalIgnoreCase) ||
                !string.Equals(Path.GetFileName(expected), "Nespamfix.exe", StringComparison.OrdinalIgnoreCase))
                throw new InvalidDataException("Не удалось подтвердить экземпляр программы для обновления.");

            executable = expected;
            var install = Path.GetDirectoryName(expected)!;
            EnsurePlainPath(install);
            _ = parent.Handle;
            using (File.Create(Path.Combine(work, "ready"))) { }
            if (!parent.WaitForExit(30000)) throw new IOException("Программа не завершилась за 30 секунд.");
            parentExited = true;

            var incoming = Path.Combine(work, "incoming");
            var backup = Directory.CreateDirectory(Path.Combine(work, "backup")).FullName;
            foreach (var source in EnumeratePlainFiles(incoming))
            {
                string relative = Path.GetRelativePath(incoming, source);
                if (!IsPackagedPath(relative.Replace('\\', '/'))) throw new InvalidDataException("Недопустимый путь обновления.");
                string target = Path.Combine(install, relative);
                EnsurePlainPath(Path.GetDirectoryName(target)!);
                Directory.CreateDirectory(Path.GetDirectoryName(target)!);
                string? previous = null;
                if (File.Exists(target))
                {
                    if ((File.GetAttributes(target) & FileAttributes.ReparsePoint) != 0)
                        throw new IOException("Файл установки перенаправлен.");
                    previous = Path.Combine(backup, relative);
                    Directory.CreateDirectory(Path.GetDirectoryName(previous)!);
                    File.Copy(target, previous);
                }

                ReplaceFile(source, target);
                changed.Add((target, previous));
            }

            using var next = Launch(executable, args, work);
            if (next.WaitForExit(5000)) throw new IOException("Новая версия завершилась при запуске.");
            ServiceDebugLog.Write("update", "Обновление установлено. Новая версия запущена.");
            return 0;
        }
        catch (Exception ex)
        {
            ServiceDebugLog.Write("update", $"Установка не удалась: {ServiceDebugLog.Compact(ex.Message)}");
            bool restored = true;
            foreach (var (target, backup) in changed.AsEnumerable().Reverse())
            {
                try
                {
                    if (backup is null) File.Delete(target);
                    else ReplaceFile(backup, target);
                }
                catch (Exception rollbackError) when (rollbackError is IOException or UnauthorizedAccessException)
                {
                    restored = false;
                    ServiceDebugLog.Write("update", $"Файл не восстановлен: {Path.GetFileName(target)}.");
                }
            }

            if (restored && parentExited && executable is not null)
            {
                try { using var restoredApp = Launch(executable, args, work); }
                catch (Exception restartError) { ServiceDebugLog.Write("update", $"Предыдущая версия не запущена: {restartError.Message}"); }
            }
            return 1;
        }
    }

    private static Process Launch(string exe, string[] arguments, string work)
    {
        var start = new ProcessStartInfo(exe) { UseShellExecute = false, WorkingDirectory = Path.GetDirectoryName(exe)! };
        start.ArgumentList.Add("--restarted");
        start.ArgumentList.Add("--update-cleanup=" + Path.GetFileName(work));
        start.ArgumentList.Add("--update-worker-pid=" + Environment.ProcessId);
        foreach (var arg in arguments.Skip(4).Where(arg => arg is ResumeVpnArgument or ResumeZapretArgument))
            start.ArgumentList.Add(arg);
        return Process.Start(start) ?? throw new IOException("Не удалось запустить Nespamfix.");
    }

    private static void ReplaceFile(string source, string target)
    {
        var temporary = $"{target}.{Guid.NewGuid():N}.update";
        try
        {
            File.Copy(source, temporary);
            File.Move(temporary, target, overwrite: true);
        }
        finally { File.Delete(temporary); }
    }

    private static bool IsPackagedPath(string path)
    {
        string[] parts = path.Split('/');
        if (parts.Any(part => string.IsNullOrEmpty(part) || part is "." or ".." || part.EndsWith('.') ||
            part.EndsWith(' ') || part.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0)) return false;
        return parts.Length == 1
            ? path is "Nespamfix.exe" or "NespamfixVpnRelay.exe" or "Nespamfix.deps.json" or
                "Nespamfix.runtimeconfig.json" or "LICENSE" or "NOTICE" ||
                path.EndsWith(".dll", StringComparison.OrdinalIgnoreCase) || path.EndsWith(".pdb", StringComparison.OrdinalIgnoreCase)
            : parts[0] is "Vpn" or "Licenses";
    }

    internal static IEnumerable<string> EnumeratePlainFiles(string directory)
    {
        EnsurePlainPath(directory);
        foreach (var item in new DirectoryInfo(directory).EnumerateFileSystemInfos())
        {
            if ((item.Attributes & FileAttributes.ReparsePoint) != 0) throw new IOException("Перенаправленный файл обновления.");
            if (item is DirectoryInfo subdirectory)
            {
                foreach (var file in EnumeratePlainFiles(subdirectory.FullName)) yield return file;
            }
            else yield return item.FullName;
        }
    }

    internal static void EnsurePlainPath(string path)
    {
        for (DirectoryInfo? directory = new(path); directory is not null; directory = directory.Parent)
            if (directory.Exists && (directory.Attributes & FileAttributes.ReparsePoint) != 0)
                throw new IOException("Папка обновления перенаправлена. Распакуйте проверенный ZIP вручную.");
    }

    private static bool IsWorkDirectory(string work)
    {
        string name = Path.GetFileName(work);
        return string.Equals(Path.GetDirectoryName(work), ProgramFiles, StringComparison.OrdinalIgnoreCase) &&
            name.StartsWith(WorkPrefix, StringComparison.Ordinal) && Guid.TryParseExact(name[WorkPrefix.Length..], "N", out _);
    }

    internal static async Task CleanupAfterWorkerAsync(string[] arguments)
    {
        const string prefix = "--update-cleanup=";
        const string processPrefix = "--update-worker-pid=";
        var name = arguments.FirstOrDefault(arg => arg.StartsWith(prefix, StringComparison.Ordinal))?[prefix.Length..];
        if (name is null || Path.GetFileName(name) != name) return;
        var work = Path.Combine(ProgramFiles, name);
        if (!IsWorkDirectory(work)) return;
        var pidText = arguments.FirstOrDefault(arg => arg.StartsWith(processPrefix, StringComparison.Ordinal))?[processPrefix.Length..];
        if (!int.TryParse(pidText, out int pid)) return;
        try
        {
            using var worker = Process.GetProcessById(pid);
            if (!string.Equals(worker.MainModule?.FileName, Path.Combine(work, "Nespamfix.exe"), StringComparison.OrdinalIgnoreCase))
                return;
            using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(20));
            await worker.WaitForExitAsync(timeout.Token);
            if (worker.ExitCode != 0) return; // Keep failed updates and backups for recovery.
        }
        catch (ArgumentException) { return; }
        catch (Exception ex) when (ex is InvalidOperationException or System.ComponentModel.Win32Exception or OperationCanceledException)
        { return; }
        DeleteWork(work);
    }

    internal static async Task CancelStartAsync(Process worker, string work)
    {
        // The runtime may still be loading DLLs from work when startup times out.
        try
        {
            if (!worker.HasExited) worker.Kill();
            using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(5));
            await worker.WaitForExitAsync(timeout.Token);
        }
        catch (InvalidOperationException) { } // Never started or already exited.
        catch (Exception ex) when (ex is System.ComponentModel.Win32Exception or OperationCanceledException)
        {
            ServiceDebugLog.Write("update", $"Остановка установщика не подтверждена, файлы сохранены: {ex.Message}");
            return;
        }
        DeleteWork(work);
    }

    internal static void DeleteWork(string work)
    {
        if (!IsWorkDirectory(work) || !Directory.Exists(work)) return;
        try
        {
            _ = EnumeratePlainFiles(work).Count();
            Directory.Delete(work, recursive: true);
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        { ServiceDebugLog.Write("update", "Не удалось удалить временные файлы установки."); }
    }
}
