using System.Reflection;
using System.Text.RegularExpressions;

namespace NetFix;

public static class AppVersion
{
    public static string Current { get; } = ReadCurrent();

    public static string Display => $"v{Current}";

    private static string ReadCurrent()
    {
        var assembly = typeof(AppVersion).Assembly;
        var informational = assembly.GetCustomAttribute<AssemblyInformationalVersionAttribute>()
            ?.InformationalVersion.Split('+', 2)[0];
        var fallback = assembly.GetName().Version;
        return string.IsNullOrWhiteSpace(informational)
            ? fallback?.ToString(fallback.Revision > 0 ? 4 : 3) ?? "1.0.0"
            : informational;
    }

    internal readonly record struct ReleaseVersion(Version Number, int? Candidate) : IComparable<ReleaseVersion>
    {
        private static readonly Regex Pattern = new(
            @"\A(?<version>(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*))?)(?:-rc\.(?<candidate>[1-9][0-9]*))?\z",
            RegexOptions.CultureInvariant | RegexOptions.NonBacktracking);

        internal static bool TryParse(string value, out ReleaseVersion version)
        {
            version = default;
            var match = Pattern.Match(value);
            if (!match.Success || !Version.TryParse(match.Groups["version"].Value, out var number))
                return false;

            var candidateText = match.Groups["candidate"];
            int? candidate = null;
            if (candidateText.Success)
            {
                if (!int.TryParse(candidateText.Value, out int parsed)) return false;
                candidate = parsed;
            }

            version = new ReleaseVersion(number, candidate);
            return true;
        }

        public int CompareTo(ReleaseVersion other)
        {
            int versionComparison = Number.CompareTo(other.Number);
            if (versionComparison != 0) return versionComparison;
            if (Candidate is { } candidate)
                return other.Candidate is { } otherCandidate ? candidate.CompareTo(otherCandidate) : -1;
            return other.Candidate.HasValue ? 1 : 0;
        }

        // A preview can be tested without taking over the user's stable logon task.
        internal bool CanReplaceAutostart(ReleaseVersion registered, string registeredPath)
        {
            // Only the two local builds made before restoring the NetFix version prefix.
            if (Candidate is null && registered.Number is { Major: 1, Minor: 2, Build: 2, Revision: 1 or 2 } &&
                System.Diagnostics.FileVersionInfo.GetVersionInfo(registeredPath).ProductVersion ==
                    $"{registered.Number}+0f6d9dd5cbbd0266a441d5dc5618609c162839f2")
                return true;
            return Candidate.HasValue != registered.Candidate.HasValue
                ? !Candidate.HasValue
                : CompareTo(registered) >= 0;
        }

        // These previews were built before 1.2.1.4 despite their higher version number.
        internal bool IsLegacyPreview => Number == new Version(1, 2, 2) && Candidate is >= 1 and <= 9;
        internal bool SupportsHandoff => Number >= new Version(1, 2, 1, 4) && !IsLegacyPreview;

        public override string ToString() => Candidate is { } candidate ? $"{Number}-rc.{candidate}" : Number.ToString();
    }
}
