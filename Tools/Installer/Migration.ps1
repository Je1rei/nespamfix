[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateSet('Detect', 'Check', 'Apply', 'Remove')][string]$Mode,
    [Parameter(Mandatory)][string]$InstallDir,
    [string]$OldDir
)

$ErrorActionPreference = 'Stop'
$installedExe = Join-Path $InstallDir 'Nespamfix.exe'
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$user = [Security.Principal.WindowsIdentity]::GetCurrent()
$data = Join-Path ([Environment]::GetFolderPath('ApplicationData')) 'Nespamfix'

function Get-NespamfixExe([string]$Command) {
    $Command = [Environment]::ExpandEnvironmentVariables($Command.Trim())
    if ($Command -match '^"([^"]+)"(?:\s|$)') { $Command = $Matches[1] }
    elseif ($Command -match '^(.+?\.exe)(?:\s|$)') { $Command = $Matches[1] }
    if ([IO.Path]::IsPathRooted($Command) -and [IO.Path]::GetFileName($Command) -ieq 'Nespamfix.exe') {
        return $Command
    }
}

function Test-TaskOwner($Task) {
    if (!$Task -or @($Task.Actions).Count -ne 1 -or !$Task.Actions[0].Execute) { return $false }
    if (!(Get-NespamfixExe $Task.Actions[0].Execute)) { return $false }
    if (@($Task.Triggers).Count -ne 1 -or $Task.Triggers[0].CimClass.CimClassName -ne 'MSFT_TaskLogonTrigger') {
        return $false
    }
    foreach ($account in @($Task.Principal.UserId, $Task.Triggers[0].UserId)) {
        if (!$account) { return $false }
        if ($account -ieq $user.Name -or $account -eq $user.User.Value) { continue }
        try {
            $sid = ([Security.Principal.NTAccount]$account).Translate([Security.Principal.SecurityIdentifier])
            if ($sid -ne $user.User) { return $false }
        } catch { return $false }
    }
    return $true
}

try {
    $task = Get-ScheduledTask -TaskPath '\' | Where-Object TaskName -eq 'Nespamfix'
    $runValue = if (Test-Path -LiteralPath $runKey) { (Get-Item -LiteralPath $runKey).GetValue('Nespamfix') }
    $runExe = if ($runValue) { Get-NespamfixExe $runValue }
    $ownedTask = Test-TaskOwner $task
    $taskExe = if ($ownedTask) { Get-NespamfixExe $task.Actions[0].Execute }

    $processes = @(Get-Process -Name Nespamfix -ErrorAction SilentlyContinue)

    if ($Mode -eq 'Detect') {
        $candidates = @($processes | ForEach-Object Path) + @($taskExe, $runExe)
        foreach ($candidate in $candidates) {
            if ($candidate -and $candidate -ine $installedExe -and (Test-Path -LiteralPath $candidate -PathType Leaf)) {
                $detected = Join-Path $PSScriptRoot 'legacy-path.txt'
                [IO.File]::WriteAllText($detected, [IO.Path]::GetDirectoryName($candidate), [Text.UTF8Encoding]::new($false))
                break
            }
        }
        exit 0
    }

    if ($Mode -eq 'Remove') {
        if ($ownedTask -and $taskExe -ieq $installedExe) {
            Unregister-ScheduledTask -InputObject $task -Confirm:$false
        }
        if ($runExe -and $runExe -ieq $installedExe) {
            Remove-ItemProperty -LiteralPath $runKey -Name 'Nespamfix'
        }
        exit 0
    }

    if ($processes.Count) { exit 10 }
    if ($OldDir -and !(Test-Path -LiteralPath (Join-Path $OldDir 'Nespamfix.exe') -PathType Leaf)) { exit 11 }
    if ($task -and !$ownedTask) { exit 13 }
    $sessionId = [Diagnostics.Process]::GetCurrentProcess().SessionId
    $shell = Get-CimInstance Win32_Process -Filter "Name='explorer.exe' AND SessionId=$sessionId" |
        Select-Object -First 1
    if ($shell) {
        $owner = Invoke-CimMethod -InputObject $shell -MethodName GetOwnerSid
        if ($owner.ReturnValue -eq 0 -and $owner.Sid -ne $user.User.Value) { exit 14 }
    }

    if ($Mode -eq 'Check') {
        $dotnet = Join-Path $env:ProgramFiles 'dotnet\dotnet.exe'
        if (!(Test-Path -LiteralPath $dotnet -PathType Leaf) -or
            !(& $dotnet --list-runtimes | Where-Object { $_ -match '^Microsoft\.WindowsDesktop\.App (?:[89]|\d{2,})\.\d+\.\d+ ' })) {
            exit 12
        }
        exit 0
    }

    if ($OldDir) {
        [IO.Directory]::CreateDirectory($data) | Out-Null
        foreach ($file in 'settings.json', 'settings.json.bak', '.onboarded', 'zapret_configs.json', 'zapret_configs_v2.json') {
            $source = Join-Path $OldDir $file
            $destination = Join-Path $data $file
            if ((Test-Path -LiteralPath $source -PathType Leaf) -and !(Test-Path -LiteralPath $destination)) {
                [IO.File]::Copy($source, $destination, $false)
            }
        }
    }

    if ($ownedTask -or $runExe) {
        $action = New-ScheduledTaskAction -Execute $installedExe -Argument '--autostart' -WorkingDirectory $InstallDir
        if ($ownedTask) {
            if ($taskExe -ine $installedExe -or $task.Actions[0].Arguments -ne '--autostart' -or
                $task.Actions[0].WorkingDirectory -ine $InstallDir) {
                Set-ScheduledTask -TaskPath $task.TaskPath -TaskName $task.TaskName -Action $action | Out-Null
            }
            if ($runExe -and !$task.Settings.Enabled) {
                Enable-ScheduledTask -InputObject $task | Out-Null
            }
        } else {
            $principal = New-ScheduledTaskPrincipal -UserId $user.Name -LogonType Interactive -RunLevel Highest
            $trigger = New-ScheduledTaskTrigger -AtLogOn -User $user.Name
            $settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit ([TimeSpan]::Zero)
            Register-ScheduledTask -TaskPath '\' -TaskName 'Nespamfix' -Action $action -Trigger $trigger -Principal $principal -Settings $settings | Out-Null
        }
        if ($runExe) {
            Remove-ItemProperty -LiteralPath $runKey -Name 'Nespamfix'
        }
    }
    exit 0
} catch {
    Write-Error -ErrorRecord $_ -ErrorAction Continue
    exit 1
}
