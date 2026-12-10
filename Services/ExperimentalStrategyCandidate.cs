using System.Diagnostics;
using System.Globalization;
using System.IO;

namespace NetFix.Services;

internal sealed class ExperimentalStrategyCandidate(int[] splitPoints)
{
    private readonly string _positions = string.Join(",", splitPoints.Select(point => point.ToString(CultureInfo.InvariantCulture)));

    public string Name => $"TCP · {string.Join(" / ", splitPoints)} байт";

    public static ExperimentalStrategyCandidate[] Generate()
    {
        int[] points = [64, 128, 256, 512];
        return [.. points.Select(point => new ExperimentalStrategyCandidate([point])),
            .. points.Zip(points.Skip(1), (first, second) => new ExperimentalStrategyCandidate([first, second]))];
    }

    private string[] Arguments(string domains) =>
    [
        "--wf-tcp-out=443", @"--lua-init=@..\lua\zapret-lib.lua", @"--lua-init=@..\lua\zapret-antidpi.lua",
        "--filter-tcp=443", "--filter-l7=tls", $"--hostlist-domains={domains}", "--payload=tls_client_hello",
        $"--lua-desync=multisplit:pos={_positions}",
    ];

    public ProcessStartInfo CreateStart(string root, string domains, bool dryRun = false)
    {
        var bin = Path.Combine(root, "bin");
        var executable = Path.Combine(bin, ZapretPaths.BinaryNameFor(ZapretPaths.GenerationV2));
        var lua = Path.Combine(root, "lua");
        foreach (var path in new[] { Path.GetDirectoryName(root)!, root, bin, executable, lua,
            Path.Combine(lua, "zapret-lib.lua"), Path.Combine(lua, "zapret-antidpi.lua") })
        {
            if ((File.GetAttributes(path) & FileAttributes.ReparsePoint) != 0)
                throw new InvalidDataException("Файл или папка Zapret 2 перенаправлены в другое место.");
        }

        var start = new ProcessStartInfo(executable)
        {
            WorkingDirectory = bin,
            UseShellExecute = false,
            CreateNoWindow = true,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
        };
        if (dryRun) start.ArgumentList.Add("--dry-run");
        foreach (var argument in Arguments(domains)) start.ArgumentList.Add(argument);
        return start;
    }

    public string ToStrategyFile(string domains) =>
        "@echo off\r\nsetlocal\r\nset \"BIN=%~dp0bin\\\"\r\ncd /d \"%BIN%\" || exit /b 1\r\n" +
        $"start \"\" /min \"%BIN%winws2.exe\" {string.Join(' ', Arguments(domains))}\r\n";
}
