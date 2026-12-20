using System.Collections.Generic;
using System.Linq;

namespace NetFix.Models;

public class ZapretConfig
{
    public string Name { get; set; } = "";
    public string? CustomName { get; set; } = null;
    public string DisplayName => !string.IsNullOrWhiteSpace(CustomName) ? CustomName : Name;
    public Dictionary<string, ServiceTestResult> Tests { get; set; } = new();
    public int SuccessCount { get; set; }
    public int ErrorCount { get; set; }
    public int AveragePing { get; set; }
    [System.Text.Json.Serialization.JsonIgnore]
    public int PingSortKey => AveragePing > 0 ? AveragePing : int.MaxValue;
    [System.Text.Json.Serialization.JsonIgnore]
    public string PingText => AveragePing > 0 ? $"{AveragePing} мс" : "- мс";
    public bool IsValid { get; set; }
    public string? SteamRulesTested { get; set; }
    public bool IsPartiallyUsable => !IsValid && SuccessCount > 0;
    [System.Text.Json.Serialization.JsonIgnore]
    public int TotalTests => Tests.Count > 0 ? Tests.Count : SuccessCount + ErrorCount;
    internal int DisplayPassed => Services.SteamScan.DisplayCounts(this).Passed;
    internal int DisplayTotal => Services.SteamScan.DisplayCounts(this).Total;
    // Generated BAT metadata contains aggregate results only, confirmed twice before saving.
    internal string[] ConfirmedSteamKeys { get; set; } = [];

    // The full scan owns the cached counters. Filter only the copy used by the picker.
    internal ZapretConfig FilterSteam(Func<string, bool> include, bool complete = true)
    {
        if (Tests.Count == 0 && ConfirmedSteamKeys.Length != 0)
        {
            var generated = (ZapretConfig)MemberwiseClone();
            generated.ConfirmedSteamKeys = ConfirmedSteamKeys.Where(include).ToArray();
            generated.SuccessCount -= ConfirmedSteamKeys.Length - generated.ConfirmedSteamKeys.Length;
            generated.IsValid &= complete;
            return generated;
        }
        var hidden = Tests.Where(t => t.Value.TransferOk.HasValue && !include(t.Key)).ToArray();
        if (hidden.Length == 0 && complete) return this;
        var view = (ZapretConfig)MemberwiseClone();
        view.Tests = new(Tests);
        foreach (var (key, test) in hidden)
        {
            view.Tests.Remove(key);
            if (test.IsSuccess) view.SuccessCount--;
            else view.ErrorCount--;
        }
        view.IsValid = complete && view.TotalTests > 0 && view.SuccessCount == view.TotalTests && view.ErrorCount == 0;
        return view;
    }

    public bool IsGenerated { get; set; }
    public bool IsFromMod { get; set; } = false;
    public string? ModName { get; set; } = null;
}

public class ServiceTestResult
{
    public string ServiceName { get; set; } = "";
    public string HttpStatus { get; set; } = "";
    public string Tls12Status { get; set; } = "";
    public string Tls13Status { get; set; } = "";
    public int Ping { get; set; }

    public bool? TransferOk { get; set; }
    public string? TransferDetails { get; set; }

    public bool IsSuccess => TransferOk ??
        (HttpStatus == "OK" && (Tls12Status == "OK" || Tls13Status == "OK"));
}

public class ZapretConfigCache
{
    public string LastTested { get; set; } = "";
    public string CurrentConfig { get; set; } = "";
    public List<ZapretConfig> ValidConfigs { get; set; } = [];
    public List<ZapretConfig> PartialConfigs { get; set; } = [];
    private List<string> _favoriteConfigs = [];
    public List<string> FavoriteConfigs
    {
        get => _favoriteConfigs ??= [];
        set => _favoriteConfigs = value ?? [];
    }

    public bool HasAnyConfigs => ValidConfigs.Count > 0 || PartialConfigs.Count > 0;

    public string GetDisplayName(string configName)
    {
        var cfg = ValidConfigs.FirstOrDefault(c => c.Name == configName)
               ?? PartialConfigs.FirstOrDefault(c => c.Name == configName);
        return cfg?.DisplayName ?? configName;
    }

    public List<ZapretConfig> GetSelectableConfigs()
    {
        var list = new List<ZapretConfig>();
        list.AddRange(ValidConfigs.OrderBy(c => c.PingSortKey));
        list.AddRange(PartialConfigs.OrderByDescending(c => c.SuccessCount).ThenBy(c => c.PingSortKey));

        if (FavoriteConfigs is { Count: > 0 })
        {
            return list
                .OrderByDescending(c => FavoriteConfigs.Contains(c.Name))
                .ToList();
        }

        return list;
    }
}
