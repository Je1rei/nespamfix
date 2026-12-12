# Inserted only into a per-run copy of the stock standard test, while its strategy is active.
$steamChecks = @(
    @('Store', 'store.steampowered.com/about/', 'html'),
    @('Community', 'steamcommunity.com/', 'html'),
    @('API', 'api.steampowered.com/ISteamWebAPIUtil/GetServerInfo/v1/', 'api'),
    @('Akamai', 'shared.akamai.steamstatic.com/store_item_assets/steam/apps/292030/header.jpg', 'image'),
    @('Fastly', 'shared.fastly.steamstatic.com/store_item_assets/steam/apps/292030/header.jpg', 'image'),
    @('Avatars', 'avatars.akamai.steamstatic.com/fef49e7fa7e1997310d705b2a6158ff8dc1cdfeb_full.jpg', 'avatar'),
    @('CloudS3', 'steamcloud-dub.s3.dualstack.eu-west-1.amazonaws.com/', 's3'),
    @('CloudGoogle', 'steamcloud-eu-ams.storage.googleapis.com/', 'google'),
    @('CloudAzure', 'steamcloudams2.blob.core.windows.net/', 'azure'),
    @('S3Transfer', 'amazon-ssm-eu-west-1.s3.dualstack.eu-west-1.amazonaws.com/latest/debian_amd64/amazon-ssm-agent.deb', 'range')
)
$steamJobs = foreach ($check in $steamChecks) {
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = Join-Path $env:SystemRoot 'System32\curl.exe'
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $psi.RedirectStandardOutput = $true
    $limits = if ($check[2] -eq 'range') { '--range 0-65535 --max-filesize 65536' } else { '--max-filesize 2097152' }
    $psi.Arguments = '-q --noproxy * -4 -s --http1.1 --connect-timeout 5 --max-time 8 -D - -o NUL -w "RESULT %{http_code} %{size_download} %{time_total}" ' + $limits + ' https://' + $check[1]
    try {
        $p = [Diagnostics.Process]::Start($psi)
        [pscustomobject]@{ Check=$check; Proc=$p; Read=$p.StandardOutput.ReadToEndAsync() }
    } catch { Write-Host ("[STEAM] {0} FAIL 000 0 0 -1" -f $check[0]) }
}
$steamClock = [Diagnostics.Stopwatch]::StartNew()
foreach ($job in $steamJobs) {
    $ok = $false
    $code = '000'; $bytes = 0; $seconds = '0'; $exitCode = -1
    try {
        if (!$job.Proc.WaitForExit([Math]::Max(1, [int](9500 - $steamClock.ElapsedMilliseconds)))) {
            $job.Proc.Kill()
        } else {
            $exitCode = $job.Proc.ExitCode
            $headers = $job.Read.GetAwaiter().GetResult()
            if ($headers -match 'RESULT (\d{3}) (\d+) ([0-9.]+)$') {
                $code = $Matches[1]; $bytes = [long]$Matches[2]; $seconds = $Matches[3]
                $ok = switch ($job.Check[2]) {
                    'html'   { $code -eq '200' -and $bytes -ge 4096 -and $headers -match '(?im)^Content-Type:\s*text/html' -and $headers -match '(?im)^Set-Cookie:\s*(sessionid|steamCountry|browserid)=' }
                    'api'    { $code -eq '200' -and $bytes -gt 20 -and $headers -match '(?im)^Content-Type:\s*application/json' }
                    'image'  { $code -eq '200' -and $bytes -gt 20480 -and $headers -match '(?im)^Content-Type:\s*image/' }
                    'avatar' { $code -eq '200' -and $bytes -gt 512 -and $headers -match '(?im)^Content-Type:\s*image/' }
                    's3'     { $code -eq '403' -and $headers -match '(?im)^x-amz-request-id:' }
                    'google' { $code -eq '403' -and $headers -match '(?im)^x-guploader-uploadid:' }
                    'azure'  { $code -in '400','403' -and $headers -match '(?im)^x-ms-request-id:' }
                    'range'  { $code -eq '206' -and $bytes -eq 65536 -and $headers -match '(?im)^Content-Range:\s*bytes 0-65535/' -and $headers -match '(?im)^x-amz-request-id:' }
                }
            }
        }
    } catch { $ok = $false }
    finally { $job.Proc.Dispose() }
    $state = if ($ok -and $exitCode -eq 0 -and $bytes -gt 0) { 'OK' } else { 'FAIL' }
    Write-Host "[STEAM] $($job.Check[0]) $state $code $bytes $seconds $exitCode"
}
