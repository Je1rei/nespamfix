using System;
using System.IO;
using System.Text.Json;

namespace NetFix.Services;

public static class TgWsProxySettingsService
{
    internal static string PathFor(string? exe) =>
        Path.Combine(!string.IsNullOrWhiteSpace(exe) && Path.IsPathFullyQualified(exe) && ForkIdentity.IsOwnedPath(exe)
            ? Path.GetDirectoryName(Path.GetFullPath(exe))! : ForkIdentity.ZapretRoot, "TgWsProxy_data", "config.json");

    private static string ConfigPath => PathFor(TgProxyConflicts.Expected);

    public static int GetPort(int fallback = 1443)
    {
        try
        {
            if (!File.Exists(ConfigPath)) return fallback;
            using var doc = JsonDocument.Parse(File.ReadAllText(ConfigPath));
            return doc.RootElement.TryGetProperty("port", out var prop) && prop.TryGetInt32(out int port) && port > 0
                ? port
                : fallback;
        }
        catch (Exception ex)
        {
            System.Diagnostics.Debug.WriteLine($"TgWsProxy port read failed: {ex.Message}");
            return fallback;
        }
    }

    public static bool ConfigExists => File.Exists(ConfigPath);

    public static bool GetCheckUpdates() => GetBool("check_updates", fallback: true);

    public static bool SetCheckUpdates(bool value) => SetBool("check_updates", value);

    public static bool GetNoSecure() => GetBool("no_secure", fallback: false);

    public static bool SetNoSecure(bool value) => SetBool("no_secure", value);

    private static bool GetBool(string key, bool fallback)
    {
        try
        {
            if (!File.Exists(ConfigPath)) return fallback;
            using var doc = JsonDocument.Parse(File.ReadAllText(ConfigPath));
            return doc.RootElement.TryGetProperty(key, out var prop) && prop.ValueKind is JsonValueKind.True or JsonValueKind.False
                ? prop.GetBoolean()
                : fallback;
        }
        catch (Exception ex) when (ex is IOException or JsonException or UnauthorizedAccessException)
        {
            System.Diagnostics.Debug.WriteLine($"TgWsProxy {key} read failed: {ex.Message}");
            return fallback;
        }
    }

    private static bool SetBool(string key, bool value)
    {
        try
        {
            if (!File.Exists(ConfigPath)) return false;

            var original = TgProxyConfig.Read(ConfigPath);
            if (!TgProxyConfig.HasBool(original.Values,key)) return false;
            var next = original.Values.DeepClone().AsObject();
            next[key] = value;
            original.Save(next);
            return true;
        }
        catch (Exception ex) when (ex is IOException or JsonException or UnauthorizedAccessException or InvalidDataException)
        {
            System.Diagnostics.Debug.WriteLine($"TgWsProxy {key} write failed: {ex.GetType().Name}");
            return false;
        }
    }

    private const string RunKeyPath = @"Software\Microsoft\Windows\CurrentVersion\Run";
    private const string RunValueName = "NespamfixTgWsProxy";
    private const string SingleInstanceMutex = @"Local\TgWsProxy_SingleInstance";

    public static bool IsRunning()
    {
        using var current = System.Diagnostics.Process.GetCurrentProcess();
        foreach (string name in TgProxyConflicts.Names)
        {
            var processes=System.Diagnostics.Process.GetProcessesByName(name);
            try
            {
                foreach(var p in processes)
                {
                    try { if(!p.HasExited && p.SessionId==current.SessionId) return true; }
                    catch(System.ComponentModel.Win32Exception) { return true; }
                    catch(InvalidOperationException) { }
                }
            }
            finally { foreach(var p in processes) p.Dispose(); }
        }
        try
        {
            if (!System.Threading.Mutex.TryOpenExisting(SingleInstanceMutex, out var mutex)) return false;
            mutex.Dispose();
            return true;
        }
        catch (UnauthorizedAccessException)
        {
            return true;
        }
    }

    public static bool RemoveOwnAutostart()
    {
        try
        {
            using var key = Microsoft.Win32.Registry.CurrentUser.OpenSubKey(RunKeyPath, writable: true);
            if (key?.GetValue(RunValueName) is not string command ||
                !string.Equals(TgProxyConflicts.CommandPath(command),TgProxyConflicts.Expected,StringComparison.OrdinalIgnoreCase)) return false;
            key.DeleteValue(RunValueName, throwOnMissingValue: false);
            return true;
        }
        catch (Exception ex)
        {
            System.Diagnostics.Debug.WriteLine($"TgWsProxy autostart removal failed: {ex.Message}");
            return false;
        }
    }
}
