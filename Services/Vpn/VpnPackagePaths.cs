using System.IO;
using System.Runtime.InteropServices;
using System.Text;

namespace NetFix.Services.Vpn;

// Store updates replace the versioned folder. Resolve the saved package identity
// for this user, preserving the relative EXE path without scanning WindowsApps.
internal static class VpnPackagePaths
{
    private const int MoreSpace = 122;

    internal static IEnumerable<string> CurrentImages(string saved)
    {
        const string marker = @"\WindowsApps\";
        int at = saved.IndexOf(marker, StringComparison.OrdinalIgnoreCase);
        if (at < 0 || !VpnApplications.IsLocalExecutable(saved)) yield break;
        int start = at + marker.Length;
        int end = saved.IndexOf('\\', start);
        if (end <= start) yield break;
        var relative = saved[(end + 1)..];
        if (Path.IsPathRooted(relative) || relative.Split('\\', '/').Any(part => part is "" or "." or "..")) yield break;

        var family = new StringBuilder(256);
        int length = family.Capacity;
        if (PackageFamilyNameFromFullName(saved[start..end], ref length, family) != 0) yield break;
        foreach (var package in RegisteredNames(family.ToString()))
        {
            int size = 0;
            if (GetPackagePathByFullName(package, ref size, null) != MoreSpace || size is <= 0 or > 32768) continue;
            var folder = new StringBuilder(size);
            if (GetPackagePathByFullName(package, ref size, folder) != 0) continue;
            var image = Path.Combine(folder.ToString(), relative);
            if (VpnApplications.IsLocalExecutable(image) && File.Exists(image)) yield return image;
        }
    }

    private static string[] RegisteredNames(string family)
    {
        int count = 0, chars = 0;
        if (GetPackagesByPackageFamily(family, ref count, null, ref chars, 0) != MoreSpace ||
            count is <= 0 or > 1024 || chars is <= 0 or > 262144) return [];
        var names = new nint[count];
        nint buffer = Marshal.AllocHGlobal(chars * sizeof(char));
        try
        {
            if (GetPackagesByPackageFamily(family, ref count, names, ref chars, buffer) != 0) return [];
            return names.Take(count).Select(pointer => Marshal.PtrToStringUni(pointer)).OfType<string>().ToArray();
        }
        finally { Marshal.FreeHGlobal(buffer); }
    }

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
    private static extern int PackageFamilyNameFromFullName(string name, ref int length, StringBuilder family);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
    private static extern int GetPackagesByPackageFamily(string family, ref int count, [Out] nint[]? names,
        ref int chars, nint buffer);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
    private static extern int GetPackagePathByFullName(string name, ref int length, StringBuilder? path);
}
