using System.Diagnostics;
using System.IO;
using System.Text;
using System.Text.Json;
using NetFix.Models;
using OwnService = NetFix.Services.ExperimentalStrategyScan.OwnService;

namespace NetFix.Services;

internal static partial class StrategyShare
{
    internal const int Limit = 64;
    internal sealed record Outcome(Preview Item, ZapretConfig? Result, string Message);
    private static int _testing;
    internal static bool Testing => Volatile.Read(ref _testing) != 0;

    internal static byte[] EncodeMany(Package[] items)
    {
        if (items.Length is < 1 or > Limit) throw Invalid();
        return items.Length == 1 ? Encode(items[0]) : JsonSerializer.SerializeToUtf8Bytes(items, Json);
    }

    internal static Package[] DecodeMany(byte[] bytes)
    {
        if (bytes.Length is < 2 or > 262144) throw Invalid();
        using var doc = JsonDocument.Parse(bytes, new JsonDocumentOptions { MaxDepth = 4 });
        if (doc.RootElement.ValueKind != JsonValueKind.Array) return [Decode(bytes)];
        if (doc.RootElement.GetArrayLength() is < 1 or > Limit) throw Invalid();
        return doc.RootElement.EnumerateArray().Select(e => Decode(Encoding.UTF8.GetBytes(e.GetRawText()))).ToArray();
    }

    internal static Preview[] ReadSelection(string[] paths, string root, int generation)
    {
        if (paths.Length is < 1 or > Limit) throw new InvalidDataException($"Выберите от 1 до {Limit} файлов.");
        var items = new Dictionary<string, Preview>(StringComparer.OrdinalIgnoreCase);
        foreach (var path in paths)
        {
            foreach (var data in ReadMany(path))
            {
                var item = Resolve(data, root, generation);
                if (items.TryGetValue(item.File, out var previous) && previous.Data != item.Data)
                    throw new InvalidDataException($"У «{item.Title}» разные настройки в выбранных файлах. Откройте их по отдельности.");
                items[item.File] = item;
                if (items.Count > Limit) throw new InvalidDataException($"За один раз можно проверить до {Limit} стратегий.");
            }
        }
        return items.Values.ToArray();
    }

    private static void Log(string text) => ServiceDebugLog.Write("import", text);

    internal static async Task<Outcome[]> TestAsync(Preview[] items, string servicePath, Action<int, string> progress, CancellationToken token)
    {
        if (Interlocked.CompareExchange(ref _testing, 1, 0) != 0)
            throw new InvalidOperationException("Проверка уже запущена.");
        try
        {
            token.ThrowIfCancellationRequested();
            if (items.Length is < 1 or > Limit || !string.Equals(servicePath, ZapretPaths.ActiveServiceBat, StringComparison.OrdinalIgnoreCase))
                throw Invalid();
            if (ExperimentalStrategyScan.IsRunning) throw new InvalidOperationException("Дождитесь окончания автогенерации.");
            if ((ZapretConfigService.CheckStockTestVpn() ?? ZapretConfigService.CheckStockTestConflict()) is { } conflict)
                throw new InvalidOperationException(conflict);
            string root = ZapretPaths.ActiveRoot;
            foreach (var item in items)
                if (Resolve(item.Data, root, ZapretPaths.Active) != item) throw Invalid();

            using var service = OwnService.Open();
            var state = service?.ReadStatus();
            if (state.HasValue && (!ZapretServiceController.IsOwnServiceRegistered() ||
                state.Value.Status.CurrentState is not (OwnService.Stopped or OwnService.Running)))
                throw new InvalidOperationException("Проверьте состояние службы Zapret и повторите.");
            int? pid = state is { Status.CurrentState: OwnService.Running } active ? (int)active.ProcessId : null;
            ExperimentalStrategyScan.EnsureNoOtherPreset(pid);
            var results = new List<Outcome>();
            var ipset = Path.Combine(root, "lists", "ipset-all.txt");
            var backup = Path.Combine(root, "lists", "ipset-all.test-backup.txt");
            if (File.Exists(backup)) throw new IOException("Осталась резервная копия IPSet от другой проверки. Проверьте папку lists перед повтором.");
            bool hadList = File.Exists(ipset);
            bool restore = false;
            try
            {
                if (pid.HasValue)
                {
                    using var proc = Process.GetProcessById(pid.Value);
                    if (proc.MainModule?.FileName is not { } exe || !ForkIdentity.IsOwnedPath(exe) ||
                        service!.ReadStatus().ProcessId != pid.Value) throw Invalid();
                    restore = true;
                    service.Stop();
                    await service.WaitForStateAsync(OwnService.Stopped, token);
                }
                foreach (var item in items)
                {
                    token.ThrowIfCancellationRequested();
                    ExperimentalStrategyScan.EnsureNoOtherPreset(null);
                    int index = results.Count;
                    progress(index, "Проверяем…");
                    if (Resolve(item.Data, root, ZapretPaths.Active) != item) throw Invalid();
                    bool temporary = Install(item, root);
                    try
                    {
                        using var flags = new Options(item, servicePath, item.File);
                        Log($"{item.File} · Steam={item.Data.Steam} · Game={item.Data.Game}");
                        var run = await ZapretConfigService.TestSingleConfigAsync(servicePath, item.File, Log, token);
                        token.ThrowIfCancellationRequested();
                        var config = ZapretConfigService.LastSingleTestResult;
                        int minimum = ZapretYoutubeWs.IsActive(root) ? 14 : 15;
                        if (config == null || !config.Name.Equals(item.File, StringComparison.OrdinalIgnoreCase) ||
                            config.Tests.Values.Count(t => !t.TransferOk.HasValue) < minimum)
                            results.Add(new(item, null, config == null ? run.message : "Проверка неполная"));
                        else
                        {
                            config.Name = item.File;
                            config.IsGenerated = item.Data.Auto != null;
                            results.Add(new(item, config, $"{config.DisplayPassed}/{config.DisplayTotal} · {config.PingText}"));
                        }
                        progress(index, results[^1].Message);
                        Log($"{item.File} · {results[^1].Message}");
                    }
                    finally
                    {
                        if (temporary) RemoveStaged(item, root);
                    }
                }
            }
            finally
            {
                try
                {
                    // The stock tester restores this itself except when cancelled mid-run.
                    if (File.Exists(backup))
                    {
                        if (File.GetAttributes(backup).HasFlag(FileAttributes.ReparsePoint)) throw Invalid();
                        if (hadList) File.Move(backup, ipset, overwrite: true);
                        else { File.Delete(ipset); File.Delete(backup); }
                    }
                    else if (!hadList && File.Exists(ipset) && string.IsNullOrWhiteSpace(File.ReadAllText(ipset))) File.Delete(ipset);
                }
                finally { if (restore) await service!.RestoreAsync(Log); }
            }
            token.ThrowIfCancellationRequested();
            return results.ToArray();
        }
        finally { Volatile.Write(ref _testing, 0); }
    }

    private static void RemoveStaged(Preview item, string root)
    {
        string path = Local(root, item.File, true);
        if (File.ReadAllText(path) != item.Body) throw new IOException("Временная стратегия была изменена. Файл сохранён.");
        File.Delete(path);
    }

    internal static ZapretConfigCache SaveTested(Outcome[] selected, string root, int generation, ZapretConfigCache cache)
    {
        if (selected.Length == 0) throw Invalid();
        var staged = new List<Preview>();
        var next = new ZapretConfigCache
        {
            LastTested = cache.LastTested, CurrentConfig = cache.CurrentConfig,
            FavoriteConfigs = [.. cache.FavoriteConfigs], ValidConfigs = [.. cache.ValidConfigs], PartialConfigs = [.. cache.PartialConfigs]
        };
        try
        {
            foreach (var outcome in selected)
            {
                var item = outcome.Item;
                if (outcome.Result is not { } result || result.Name != item.File || result.Tests.Count == 0 ||
                    Resolve(item.Data, root, generation) != item) throw Invalid();
                if (Install(item, root)) staged.Add(item);
                bool Match(ZapretConfig c) => c.Name.Equals(item.File, StringComparison.OrdinalIgnoreCase);
                result.CustomName = cache.GetSelectableConfigs().FirstOrDefault(Match)?.CustomName ??
                    (result.IsGenerated ? item.Title : null);
                next.ValidConfigs.RemoveAll(Match);
                next.PartialConfigs.RemoveAll(Match);
                (result.IsValid ? next.ValidConfigs : next.PartialConfigs).Add(result);
            }
            ZapretConfigService.SaveCacheChecked(next);
            return next;
        }
        catch
        {
            foreach (var item in staged) RemoveStaged(item, root);
            throw;
        }
    }
}
