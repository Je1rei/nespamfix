using System.IO;
using System.Text;

namespace NetFix.Services;

internal sealed record ZapretUserExclusion(string Value, bool IsDomain)
{
    public string Label => $"{Value} · {(IsDomain ? "домен" : "IP")}";
}

internal static class ZapretUserExclusions
{
    public static IEnumerable<ZapretUserExclusion> Read(string directory)
    {
        foreach (bool isDomain in new[] { false, true })
        {
            string path = ListPath(directory, isDomain);
            if (!File.Exists(path)) continue;
            foreach (string value in File.ReadLines(path).Select(EntryValue)
                         .Where(value => value.Length > 0).Distinct(StringComparer.OrdinalIgnoreCase))
                yield return new ZapretUserExclusion(value, isDomain);
        }
    }

    public static bool Change(string directory, ZapretUserExclusion entry, bool remove)
    {
        if (entry.Value.Length == 0 || entry.Value.IndexOfAny(['\r', '\n', '#']) >= 0)
            throw new InvalidDataException("Пустое или недопустимое исключение Zapret.");

        string path = ListPath(directory, entry.IsDomain);
        var lines = File.Exists(path) ? File.ReadAllLines(path).ToList() : [];
        bool IsEntry(string line) => EntryValue(line).Equals(entry.Value, StringComparison.OrdinalIgnoreCase);
        if (remove)
        {
            if (lines.RemoveAll(IsEntry) == 0) return false;
        }
        else
        {
            if (lines.Any(IsEntry)) return false;
            lines.Add(entry.Value);
        }

        string temporary = path + $".{Guid.NewGuid():N}.tmp";
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        try
        {
            File.WriteAllLines(temporary, lines, new UTF8Encoding(false));
            File.Move(temporary, path, overwrite: true);
        }
        finally { File.Delete(temporary); }
        ZapretTrafficMatcher.Invalidate();
        return true;
    }

    private static string ListPath(string directory, bool isDomain) =>
        Path.Combine(directory, "lists", isDomain ? "list-exclude-user.txt" : "ipset-exclude-user.txt");

    private static string EntryValue(string line)
    {
        int comment = line.IndexOf('#');
        return (comment < 0 ? line : line[..comment]).Trim();
    }
}
