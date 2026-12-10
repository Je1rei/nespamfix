using System.Text.RegularExpressions;
using System.Globalization;
using System.Windows.Media.Imaging;

namespace NetFix.Views;

internal static class VpnServerLabel
{
    private static readonly Dictionary<string, BitmapSource?> Flags = new(StringComparer.Ordinal);
    private static readonly Regex RegionalPair = new(@"^\uD83C[\uDDE6-\uDDFF]\uD83C[\uDDE6-\uDDFF]");
    private static readonly Regex CountryCode = new(@"^[A-Z]{2}(?=$|[^\p{L}\p{N}])");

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
