# $steamChecks is a fixed list supplied by SteamScan for the selected mode.
$pending = New-Object System.Collections.Queue
foreach ($check in $steamChecks) { $pending.Enqueue(@($check,1)) }
$active = New-Object System.Collections.ArrayList
$clock = [Diagnostics.Stopwatch]::StartNew()
try {
    while (($pending.Count -or $active.Count) -and $clock.ElapsedMilliseconds -lt 20000) {
        while ($pending.Count -and $active.Count -lt 8) {
            $entry = $pending.Dequeue()
            $check = $entry[0]
            $attempt = $entry[1]
            $psi = New-Object System.Diagnostics.ProcessStartInfo
            $psi.FileName = Join-Path $env:SystemRoot 'System32\curl.exe'
            $psi.UseShellExecute = $false
            $psi.CreateNoWindow = $true
            $psi.RedirectStandardOutput = $true
            $limits = if ($check[2] -eq 'range') { '--range 0-65535 --max-filesize 65536' } else { '--max-filesize 2097152' }
            if ($check[2] -in 'image','small') { $limits += ' --location --max-redirs 3 --proto-redir =https' }
            $psi.Arguments = '-q --noproxy * -4 -s --http1.1 --connect-timeout 5 --max-time 8 -D - -o NUL -w "RESULT %{http_code} %{size_download} %{time_total} %{time_connect} %{time_appconnect}" ' + $limits + ' https://' + $check[1]
            try {
                $p = [Diagnostics.Process]::Start($psi)
                [void]$active.Add([pscustomobject]@{ Check=$check; Attempt=$attempt; Proc=$p; Read=$p.StandardOutput.ReadToEndAsync() })
                if ($reportStarts -and $attempt -eq 1) { Write-Output ("[STEAM-START] {0}" -f $check[0]) }
            } catch { Write-Output ("[STEAM] {0} FAIL 000 0 0 -1 {1} process" -f $check[0],$attempt) }
        }
        foreach ($job in $active.ToArray()) {
            if (!$job.Proc.HasExited) { continue }
            [void]$active.Remove($job)
            $attempt = $job.Attempt
            $ok = $false
            $code = '000'; $bytes = 0; $seconds = '0'; $exitCode = -1; $stage = 'process'
            try {
                    $exitCode = $job.Proc.ExitCode
                    $headers = $job.Read.GetAwaiter().GetResult()
                    # Only inspect the terminal response when a CDN redirects an old asset URL.
                    $headers = ($headers -split '(?m)^HTTP/[^ ]+ [0-9]{3}[^\r\n]*\r?\n')[-1]
                    if ($headers -match 'RESULT (\d{3}) (\d+) ([0-9.]+) ([0-9.]+) ([0-9.]+)$') {
                        $code = $Matches[1]; $bytes = [long]$Matches[2]; $seconds = $Matches[3]
                        $stage = if ($Matches[4] -match '^0[.0]*$') { 'connect' } elseif ($Matches[5] -match '^0[.0]*$') { 'tls' } else { 'http' }
                        $ok = switch ($job.Check[2]) {
                            'html'   { $code -eq '200' -and $bytes -ge 4096 -and $headers -match '(?im)^Content-Type:\s*text/html' -and $headers -match '(?im)^Set-Cookie:\s*(sessionid|steamCountry|browserid)=' }
                            'api'    { $code -eq '200' -and $bytes -gt 20 -and $headers -match '(?im)^Content-Type:\s*application/json' }
                            'css'    { $code -eq '200' -and $bytes -gt 1024 -and $headers -match '(?im)^Content-Type:\s*text/css\b' }
                            'js'     { $code -eq '200' -and $bytes -gt 1024 -and $headers -match '(?im)^Content-Type:\s*(text|application)/javascript\b' }
                            'image'  { $code -eq '200' -and $bytes -gt 20480 -and $headers -match '(?im)^Content-Type:\s*image/' }
                            'small' { $code -eq '200' -and $bytes -gt 512 -and $headers -match '(?im)^Content-Type:\s*image/' }
                            's3'     { $code -eq '403' -and $headers -match '(?im)^x-amz-request-id:' }
                            'google' { $code -eq '403' -and $headers -match '(?im)^x-guploader-uploadid:' }
                            'azure'  { $code -in '400','403' -and $headers -match '(?im)^x-ms-request-id:' }
                            'range'  { $code -eq '206' -and $bytes -eq 65536 -and $headers -match '(?im)^Content-Range:\s*bytes 0-65535/' -and $headers -match '(?im)^x-amz-request-id:' }
                        }
                    }
            } catch { $ok = $false }
            finally { $job.Proc.Dispose() }
            $state = if ($ok -and $exitCode -eq 0 -and $bytes -gt 0) { 'OK' } else { 'FAIL' }
            $name = $job.Check[0]
            # Retry only failures before any HTTP response. A truncated body remains a failure.
            if ($attempt -eq 1 -and $exitCode -in 6,7,28,35,52,55,56 -and $bytes -eq 0 -and $code -eq '000') {
                Write-Output "[STEAM-RETRY] $name curl=$exitCode stage=$stage seconds=$seconds"
                $pending.Enqueue(@($job.Check,2))
                continue
            }
            Write-Output "[STEAM] $name $state $code $bytes $seconds $exitCode $attempt $stage"
        }
        if ($active.Count -and (!$pending.Count -or $active.Count -ge 8)) { Start-Sleep -Milliseconds 25 }
    }
} finally {
    foreach ($job in $active) {
        try { if (!$job.Proc.HasExited) { $job.Proc.Kill() } } catch {}
        $job.Proc.Dispose()
        Write-Output ("[STEAM] {0} FAIL 000 0 20 28 {1} deadline" -f $job.Check[0],$job.Attempt)
    }
    foreach ($entry in $pending) { Write-Output ("[STEAM] {0} FAIL 000 0 0 -1 {1} queued" -f $entry[0][0],$entry[1]) }
}
