using System.IO;
using System.Security.Cryptography;
using System.Text.Json;

namespace NetFix.Services.Vpn;

internal static class VpnSettingsStore
{
    private static readonly string PathToSettings = Path.Combine(ForkIdentity.DataRoot, "Vpn", "profiles.dpapi");

    public static VpnOptions Load()
    {
        if (!File.Exists(PathToSettings)) return VpnOptions.Empty;
        var plain = ProtectedData.Unprotect(File.ReadAllBytes(PathToSettings), null, DataProtectionScope.CurrentUser);
        try { return JsonSerializer.Deserialize<VpnOptions>(plain) ?? VpnOptions.Empty; }
        finally { CryptographicOperations.ZeroMemory(plain); }
    }

    public static void Save(VpnOptions options)
    {
        Directory.CreateDirectory(Path.GetDirectoryName(PathToSettings)!);
        var plain = JsonSerializer.SerializeToUtf8Bytes(options);
        byte[] cipher;
        try { cipher = ProtectedData.Protect(plain, null, DataProtectionScope.CurrentUser); }
        finally { CryptographicOperations.ZeroMemory(plain); }
        var temporary = PathToSettings + ".tmp";
        File.WriteAllBytes(temporary, cipher);
        File.Move(temporary, PathToSettings, overwrite: true);
    }
}
