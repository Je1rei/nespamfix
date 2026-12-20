using System.IO;

namespace NetFix.Services;

internal static partial class ForkIdentity
{
    public const string AppName = "Nespamfix";
    public const string OriginalAuthorUrl = "https://github.com/rupleide";
    public const string SourceRepositorySlug = "Je1rei/nespamfix";
    public const string SourceRepositoryUrl = "https://github.com/" + SourceRepositorySlug;
    public const string SourceReleasesUrl = SourceRepositoryUrl + "/releases";
    public const string ZapretRoot = @"C:\Nespamfix\Zapret";
    public const string Zapret2Root = ZapretRoot + @"\v2";

    public static string DataRoot { get; } = Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), AppName);

    public static bool IsOwnedPath(string path) => Path.GetFullPath(path).StartsWith(
        ZapretRoot + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase);
}
