using System.Text.RegularExpressions;
using System.Globalization;
using System.Windows.Media.Imaging;

namespace NetFix.Views;

internal static class VpnServerLabel
{
    private static readonly Dictionary<string, BitmapSource?> Flags = new(StringComparer.Ordinal);
    private static readonly Regex RegionalPair = new(@"^\uD83C[\uDDE6-\uDDFF]\uD83C[\uDDE6-\uDDFF]");
    private static readonly Regex CountryCode = new(@"^[A-Z]{2}(?=$|[^\p{L}\p{N}])");

    private static readonly Regex FlagAnywhere = new(@"\uD83C[\uDDE6-\uDDFF]\uD83C[\uDDE6-\uDDFF]");
    private static readonly Regex Decorations = new(@"(?:[\uD83C-\uD83E][\uDC00-\uDFFF]|[\u200D\u20E3\u2300-\u23FF\u2600-\u27BF\uFE0E\uFE0F\u2460-\u24FF\u00A9\u00AE\u2139\u2122])");
    private static readonly Regex NumberBadge = new(@"[\u2460-\u2473\u24F5-\u24FE\u2776-\u277F\u2780-\u2789\u278A-\u2793]");
    private static readonly Lazy<Dictionary<string, string>> CountryNames = new(() =>
    {
        var names = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        using var stream = typeof(VpnServerLabel).Assembly.GetManifestResourceStream("NetFix.HomeMap.Names")!;
        using var reader = new System.IO.StreamReader(stream);
        while (reader.ReadLine() is { } line)
        {
            var fields = line.Split('|');
            names[fields[1]] = names[fields[2]] = fields[0];
        }
        names["США"] = "US";
        names["Великобритания"] = "GB";
        return names;
    });

    internal static (string Name, string? Code) ForMap(string label)
    {
        var flag = FlagAnywhere.Match(label);
        var numbered = NumberBadge.Replace(label, match =>
        {
            int codePoint = match.Value[0];
            int number = codePoint switch
            {
                >= 0x2460 and <= 0x2473 => codePoint - 0x2460 + 1,
                >= 0x24F5 and <= 0x24FE => codePoint - 0x24F5 + 1,
                >= 0x2776 and <= 0x277F => codePoint - 0x2776 + 1,
                >= 0x2780 and <= 0x2789 => codePoint - 0x2780 + 1,
                _ => codePoint - 0x278A + 1,
            };
            return $" {number} ";
        });
        var clean = Regex.Replace(Decorations.Replace(numbered, " "), @"\s+", " ").Trim(' ', '-', '·', '|', ':');
        var prefix = CountryCode.Match(clean);
        string? code = flag.Success
            ? new string([(char)('A' + flag.Value[1] - '\uDDE6'), (char)('A' + flag.Value[3] - '\uDDE6')])
            : null;
        if (prefix.Success && (prefix.Value == "UK" || CountryNames.Value.ContainsValue(prefix.Value)))
        {
            code ??= prefix.Value == "UK" ? "GB" : prefix.Value;
            clean = clean[2..].TrimStart(' ', '-', '·', '|', ':');
        }
        if (code == null)
        {
            var words = Regex.Matches(clean, @"\p{L}+(?:-\p{L}+)*").Select(m => m.Value).ToArray();
            for (int i = 0; i < words.Length && code == null; i++)
                for (int length = Math.Min(5, words.Length - i); length > 0; length--)
                    if (CountryNames.Value.TryGetValue(string.Join(" ", words, i, length), out code)) break;
        }
        return (clean.Length > 0 ? clean : code ?? "VPN", code);
    }

    public static (string Name, BitmapSource? Flag) Read(string label)
    {
        var regional = RegionalPair.Match(label);
        var code = CountryCode.Match(label);
        string? country = regional.Success
            ? new string([(char)('a' + regional.Value[1] - '\uDDE6'), (char)('a' + regional.Value[3] - '\uDDE6')])
            : code.Success ? code.Value.ToLowerInvariant() : null;
        if (country == "uk") country = "gb";
        if (country is null) return (label, null);
        if (!Flags.TryGetValue(country, out var flag))
        {
            var uri = new Uri($"pack://application:,,,/Nespamfix;component/Assets/Flags/{country}.png");
            try
            {
                var bitmap = new BitmapImage(uri);
                bitmap.Freeze();
                flag = bitmap;
            }
            catch (Exception ex) when (ex is System.IO.IOException or InvalidOperationException or NotSupportedException)
            {
                flag = null;
            }
            Flags[country] = flag;
        }
        if (flag is null) return (label, null);
        var name = label[(regional.Success ? regional.Length : code.Length)..].TrimStart(' ', '\t', '-', '·', '|', ':', '\uFE0F');
        if (name.Length == 0)
        {
            try { name = new RegionInfo(country.ToUpperInvariant()).NativeName; }
            catch (ArgumentException) { name = "Сервер"; }
        }
        return (name, flag);
    }
}
