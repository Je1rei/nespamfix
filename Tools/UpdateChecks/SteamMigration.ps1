# Run in a fresh pwsh process. Reads installed strategies without starting a service or opening a driver.
param(
    [Parameter(Mandatory)][string]$AssemblyPath,
    [string]$Root = 'C:\Nespamfix\Zapret\v2'
)
$ErrorActionPreference = 'Stop'
$app = [Reflection.Assembly]::LoadFrom((Resolve-Path $AssemblyPath).Path)
$flags = [Reflection.BindingFlags]'Static,NonPublic'
$parse = $app.GetType('NetFix.Services.ZapretConfigService').GetMethod('ParseConfigArgsV2Async', $flags)
$merge = $app.GetType('NetFix.Services.ZapretVpnCaptureFilter').GetMethod('Merge', $flags)
$enum = $app.GetType('NetFix.Services.SteamMode')
$files = @(Get-ChildItem -LiteralPath $Root -Filter 'general*.bat')
if (!$files.Count) { throw 'No stock strategies found' }
$divert = (Resolve-Path (Join-Path $Root 'bin\WinDivert.dll')).Path
Add-Type -TypeDefinition @"
using System.Runtime.InteropServices;
public static class SteamPacketTest {
    [DllImport(@"$divert", EntryPoint="WinDivertHelperEvalFilter", SetLastError=true)]
    public static extern bool Match(string filter, byte[] packet, uint size, byte[] address);
}
"@
$checks = 0
foreach ($name in 'Off','Cloud','Media','All') {
    $mode = [Enum]::Parse($enum, $name)
    $media = $name -in 'Media','All'
    $scan = $app.GetType('NetFix.Services.SteamScan')
    $keys = $scan.GetMethod('KeysFor',$flags).Invoke($null, @($mode))
    $legacy = $scan.GetMethod('LegacyKeys',$flags).Invoke($null, @($mode))
    foreach ($key in 'SteamCommunityStyles','SteamCommunityScript','SteamCloudAzureSweden') {
        $included = if ($key -eq 'SteamCloudAzureSweden') { $name -in 'Cloud','All' } else { $media }
        if (($key -in $keys) -ne $included -or $key -in $legacy) { throw "$name invalid historical coverage for $key" }
    }
    foreach ($file in $files) {
        $command = $parse.Invoke($null, @($file.FullName, $Root, [Threading.CancellationToken]::None, $false, $mode)).GetAwaiter().GetResult()
        if (!$command -or $command.Contains('135.130.16.65') -ne $media -or
            ([regex]::Matches($command, '--name=SteamCommunityFastly ').Count -ne [int]$media) -or
            $command.Contains('--name=SteamCommunityFastly --filter-tcp=443 --hostlist-domains=community.fastly.steamstatic.com --import=i --payload=tls_client_hello --lua-desync=multidisorder:pos=1,midsld --new --name=SteamImages ') -ne $media -or
            $command.Contains('--name=SteamImages ') -ne $media -or
            $command.Contains('--template=h --hostlist-exclude-domains=steamcloudsweden.blob.core.windows.net ') -ne ($name -in 'Cloud','All') -or
            $command.Contains('--name=SteamCloudDUB ') -ne ($name -in 'Cloud','All')) {
            throw "$name failed for $file"
        }
    }
    $option = $merge.Invoke($null, @('', $Root, $mode, 'ifIdx == 2 or ifIdx == 7'))
    $filter = $option.Split('"')[1]
    foreach ($outbound in $true,$false) {
        foreach ($last in 65,66) {
            foreach ($port in 443,8443) {
                foreach ($protocol in 6,17) {
                    foreach ($nic in 2,7,9) {
                        $addr = [byte[]]::new(80)
                        if ($outbound) { $addr[10] = 2 }
                        $addr[16] = $nic
                        $packet = [byte[]]::new(40)
                        $packet[0] = 0x45
                        $packet[3] = 40
                        $packet[8] = 64
                        $packet[9] = $protocol
                        $packet[32] = 0x50
                        if ($protocol -eq 17) { $packet[25] = 20 }
                        $ipOffset = if ($outbound) { 16 } else { 12 }
                        $portOffset = if ($outbound) { 22 } else { 20 }
                        ([byte[]]@(135,130,16,$last)).CopyTo($packet, $ipOffset)
                        $packet[$portOffset] = $port -shr 8
                        $packet[$portOffset+1] = $port -band 255
                        $expected = $nic -ne 9 -and !($media -and $last -eq 65 -and $port -eq 443 -and $protocol -eq 6)
                        if ([SteamPacketTest]::Match($filter, $packet, 40, $addr) -ne $expected) {
                            throw "$name outbound=$outbound ip=$last port=$port protocol=$protocol nic=$nic"
                        }
                        $checks++
                    }
                }
            }
        }
    }
}
"Passed $checks packet checks and $($files.Count * 4) strategy checks."

# Feed the real retry queue two failed assets at once, then round-trip the saved variants.
$candidateType = $app.GetType('NetFix.Services.ExperimentalStrategyCandidate')
$scanType = $app.GetType('NetFix.Services.ExperimentalStrategyScan')
$shareType = $app.GetType('NetFix.Services.StrategyShare')
$targets = $scanType.GetMethod('StrategyHosts',$flags).Invoke($null,@()) -join ','
$queue = [Collections.Generic.List`1].MakeGenericType($candidateType)::new()
$all = [enum]::Parse($enum,'All')
$off = [enum]::Parse($enum,'Off')
$base = $candidateType::Generate(0)[0].WithSteam($all,$off)
$queue.Add($base)
$checkType = $scanType.GetNestedType('Check')
$attemptType = $scanType.GetNestedType('Attempt')
$checks = [Array]::CreateInstance($checkType,2)
$checks[0] = $checkType.GetConstructors()[0].Invoke(@('Community',1,$false,$null,'failed','CommunityStyles'))
$checks[1] = $checkType.GetConstructors()[0].Invoke(@('Community',1,$false,$null,'failed','CommunityScript'))
$failed = $attemptType.GetConstructors()[0].Invoke(@('test',$checks,$null,$all))
$retry = $scanType.GetMethod('TrySteamAlternative',$flags)
$temp = [IO.Directory]::CreateTempSubdirectory('Nespamfix-Community-')
$testBat = [IO.Path]::Combine($temp.FullName,'auto-generated-community.bat')
$profiles = [Collections.Generic.HashSet[string]]::new()
try {
    $methods=$app.GetType('NetFix.Services.SteamRules').GetProperty('CommunityCount',$flags).GetValue($null)
    if ($methods -lt 12) { throw 'Missing TLS variants' }
    for ($i = 0; $i -lt $methods; $i++) {
        $current = $queue[$i]
        $retry.Invoke($null,@($queue,$i,$failed))
        if ($current.Community -ne $i -or $current.Alternate -ne $off -or $queue.Count -ne [Math]::Min($methods,$i+2)) {
            throw "Unexpected retry at $i"
        }
        $body = $current.ToStrategyFile($targets)
        $recipe = $shareType.GetMethod('Identify',$flags).Invoke($null,@($body))
        $rendered = $shareType.GetMethod('Render',$flags).Invoke($null,@($recipe))
        if ($rendered.ToStrategyFile($targets) -cne $body) { throw "Invalid recipe $i" }
        [IO.File]::WriteAllText($testBat,$body)
        foreach ($name in 'Off','Cloud','Media','All') {
            $mode = [enum]::Parse($enum,$name)
            $cmd = $parse.Invoke($null,@($testBat,$temp.FullName,[Threading.CancellationToken]::None,$false,$mode)).GetAwaiter().GetResult()
            $profile = @([regex]::Matches($cmd, '--name=SteamCommunityFastly .*?(?= --new )') | ForEach-Object Value)
            if (!$cmd -or $profile.Count -ne [int]($name -in 'Media','All')) { throw "Wrong mode $name / $i" }
            if ($name -eq 'Media' -and !$profiles.Add($profile[0])) { throw "Duplicate variant $i" }
            if ($name -eq 'All' -and $i -gt 0 -and !$body.Contains($profile[0].Replace('--hostlist-exclude-domains=steamcloudsweden.blob.core.windows.net ',''))) { throw "Changed variant $i" }
        }
        if ([IO.File]::ReadAllText($testBat) -cne $body) { throw 'Strategy rewritten' }
    }
} finally {
    [IO.File]::Delete($testBat)
    $temp.Delete()
}
"Passed $methods community variants, recipe round-trips and $($methods*4) mode transitions."
