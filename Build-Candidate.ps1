[CmdletBinding(DefaultParameterSetName = 'CoreArchive')]
param(
    [Parameter(Mandatory)] [string] $Zapret1,
    [Parameter(Mandatory)] [string] $Zapret2,
    [Parameter(Mandatory)] [string] $TelegramProxy,
    [Parameter(Mandatory, ParameterSetName = 'CoreArchive')] [string] $XrayArchive,
    [Parameter(Mandatory, ParameterSetName = 'PreviousRelease')] [string] $XrayFromRelease,
    [Parameter(Mandatory)] [string] $NativeSplitDriverPackage,
    [Parameter(Mandatory)] [string] $ProxyBridgePackage,
    [string] $NuGetPackages,
    [switch] $NoRestore
)

$ErrorActionPreference = 'Stop'
$fallback = Join-Path $PSScriptRoot 'Assets/Fallback'
$manifest = Get-Content -LiteralPath (Join-Path $fallback 'metadata.json') -Raw | ConvertFrom-Json
$componentPaths = @(
    @{ Path = $Zapret1; Name = 'zapret-fallback.zip'; Digest = $manifest.Zapret.Sha256 },
    @{ Path = $Zapret2; Name = 'zapret2-fallback.zip'; Digest = $manifest.Zapret2.Sha256 },
    @{ Path = $TelegramProxy; Name = 'tgwsproxy-fallback.exe'; Digest = $manifest.TgWsProxy.Sha256 }
)
foreach ($component in $componentPaths) {
    if ((Get-FileHash -LiteralPath $component.Path -Algorithm SHA256).Hash -ne $component.Digest) {
        throw "SHA-256 не совпадает: $($component.Name)"
    }
}
$xrayVersion = '26.11.9'
$xrayDigest = '1262522266337b824f07beb8e1375786b437683b3890105469088f8e17e0a69d'
if ($PSCmdlet.ParameterSetName -eq 'PreviousRelease') {
    $previousDigest = 'eccce73cf83cd28bc574b7b8f2bab0fa3cd106317daae9bb956f0a53e0d74ad9'
    if ((Get-FileHash -LiteralPath $XrayFromRelease -Algorithm SHA256).Hash -ne $previousDigest) {
        throw 'SHA-256 не совпадает: предыдущий релиз Nespamfix 1.2.1.9.'
    }
}
elseif ((Get-FileHash -LiteralPath $XrayArchive -Algorithm SHA256).Hash -ne $xrayDigest) {
    throw "SHA-256 не совпадает: Xray $xrayVersion"
}
$driverFiles = @{
    'mullvad-split-tunnel.sys' = '10cf25bbcfe51fd663a1fec88a98e9b858f3a579589bb2ec496b66e4fdd1b201'
    'mullvad-split-tunnel.inf' = '3dd5905e5fb98d61a942a33e8c9a5ba07c3a2de1e4f319e1fec3e54df6591608'
    'mullvad-split-tunnel.cat' = 'c599926a0327d7ae06b534f4cd039db30392e1897bb9d03e4fec3631744a4e6d'
}
foreach ($file in $driverFiles.Keys) {
    $path = Join-Path $NativeSplitDriverPackage $file
    if ((Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $driverFiles[$file]) {
        throw "SHA-256 не совпадает: $file из пакета Mullvad Split Tunnel 1.3.0.0 x64"
    }
}
$relayFiles = @{
    'ProxyBridgeCore.dll' = '8c32768dbfa2b89f13f36e038205617d11eea81d871351987a7f0c35c7d63465'
    'WinDivert.dll' = 'c1e060ee19444a259b2162f8af0f3fe8c4428a1c6f694dce20de194ac8d7d9a2'
    'WinDivert64.sys' = '8da085332782708d8767bcace5327a6ec7283c17cfb85e40b03cd2323a90ddc2'
}
foreach ($file in $relayFiles.Keys) {
    if ((Get-FileHash -LiteralPath (Join-Path $ProxyBridgePackage $file) -Algorithm SHA256).Hash -ne $relayFiles[$file]) {
        throw "SHA-256 не совпадает: $file из ProxyBridge 4.4.0 Windows x64"
    }
}
foreach ($component in $componentPaths) {
    $destination = Join-Path $fallback $component.Name
    if ((Resolve-Path -LiteralPath $component.Path).ProviderPath -ne $destination) {
        Copy-Item -LiteralPath $component.Path -Destination $destination -Force
    }
}

$artifactRoot = Join-Path $PSScriptRoot 'artifacts'
$project = Join-Path $PSScriptRoot 'NetFix.csproj'
$version = (& dotnet msbuild $project -getProperty:Version -nologo | Select-Object -Last 1)
if ($LASTEXITCODE -ne 0 -or $version -notmatch '^\d+\.\d+\.\d+\.\d+$') {
    throw 'Ожидается версия NetFix плюс номер сборки Nespamfix, например 1.2.1.31.'
}
$name = "Nespamfix-$version-win-x64-candidate-" + (Get-Date -Format 'yyyyMMdd-HHmmss')
$output = Join-Path $artifactRoot $name
$compile = Join-Path $artifactRoot 'native'
New-Item -ItemType Directory -Path $compile -Force | Out-Null
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
$install = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (-not $install) { throw 'Не найден Visual Studio C++ x64.' }
$compiler = Join-Path $install 'VC/Auxiliary/Build/vcvars64.bat'
$native = Join-Path $PSScriptRoot 'Native/VpnGuard/VpnGuard.cpp'
$guard = Join-Path $compile 'NespamfixVpnGuard.exe'
$object = Join-Path $compile 'VpnGuard.obj'
$batch = Join-Path $compile 'compile.cmd'
@"
@echo off
call "$compiler" >nul
if errorlevel 1 exit /b 1
cl /nologo /std:c++20 /EHsc /W4 /O2 /MT /Fo"$object" /Fe"$guard" "$native"
"@ | Set-Content -LiteralPath $batch -Encoding ascii
& cmd.exe /d /c $batch
if ($LASTEXITCODE -ne 0) { throw 'Ошибка сборки киллсвитча.' }

$bypass = Join-Path $compile 'NespamfixBypass.exe'
$originalGoos = $env:GOOS
$originalGoarch = $env:GOARCH
Push-Location (Join-Path $PSScriptRoot 'Native/VpnBypass')
try {
    $env:GOOS = 'windows'
    $env:GOARCH = 'amd64'
    & go mod verify
    if ($LASTEXITCODE -ne 0) { throw 'Проверка зависимостей контроллера прямого маршрута не пройдена.' }
    & go build -mod=readonly -buildvcs=false -trimpath -o $bypass .
    if ($LASTEXITCODE -ne 0) { throw 'Не удалось собрать контроллер прямого маршрута.' }
}
finally {
    $env:GOOS = $originalGoos
    $env:GOARCH = $originalGoarch
    Pop-Location
}

$publish = @('publish', $project, '-c', 'Release', '-p:Platform=x64', '--self-contained', 'false', '-o', $output)
if ($NoRestore) {
    $publish += '--no-restore'
}
if ($NuGetPackages) {
    $publish += @('--source', $NuGetPackages, "-p:RestorePackagesPath=$NuGetPackages", '-p:NuGetAudit=false')
}
& dotnet @publish
if ($LASTEXITCODE -ne 0) { throw 'Ошибка сборки Nespamfix.' }

$vpn = Join-Path $output 'Vpn'
$core = Join-Path $vpn 'Xray'
New-Item -ItemType Directory -Path $core -Force | Out-Null
Copy-Item -LiteralPath $guard -Destination $vpn
Copy-Item -LiteralPath $bypass -Destination $vpn
Copy-Item -LiteralPath (Join-Path $output 'Nespamfix.exe') -Destination (Join-Path $output 'NespamfixVpnRelay.exe')
$relay = Join-Path $vpn 'ProxyBridge'
New-Item -ItemType Directory -Path $relay | Out-Null
foreach ($file in $relayFiles.Keys) {
    Copy-Item -LiteralPath (Join-Path $ProxyBridgePackage $file) -Destination $relay
}
$driverOutput = Join-Path $vpn 'NativeSplitDriver'
New-Item -ItemType Directory -Path $driverOutput | Out-Null
foreach ($file in $driverFiles.Keys) {
    Copy-Item -LiteralPath (Join-Path $NativeSplitDriverPackage $file) -Destination $driverOutput
}
if ($PSCmdlet.ParameterSetName -eq 'PreviousRelease') {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $priorRelease = [IO.Compression.ZipFile]::OpenRead((Resolve-Path -LiteralPath $XrayFromRelease).ProviderPath)
    try {
        $prefix = 'Nespamfix-1.2.1.9-win-x64/Vpn/Xray/'
        foreach ($entry in $priorRelease.Entries) {
            if ($entry.Name -and $entry.FullName -eq ($prefix + $entry.Name) -and $entry.Name -notin @('.', '..')) {
                [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, (Join-Path $core $entry.Name))
            }
        }
        $patchedCoreDigest = '09437ab21cba475cb33730941a1054f9800ff359844e6d2b642d7fc2efe1dc58'
        if ((Get-FileHash -LiteralPath (Join-Path $core 'xray.exe') -Algorithm SHA256).Hash -ne $patchedCoreDigest) {
            throw 'Не удалось извлечь проверенное ядро Xray из релиза Nespamfix 1.2.1.9.'
        }
    }
    finally { $priorRelease.Dispose() }
}
else {
    Expand-Archive -LiteralPath $XrayArchive -DestinationPath $core
}
foreach ($file in 'LICENSE', 'NOTICE') {
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot $file) -Destination $output
}
$licenses = New-Item -ItemType Directory -Path (Join-Path $output 'Licenses') -Force
Get-ChildItem -LiteralPath (Join-Path $PSScriptRoot 'Assets/Licenses') | Copy-Item -Destination $licenses.FullName -Recurse -Force
Compress-Archive -LiteralPath $output -DestinationPath (Join-Path $artifactRoot "$name.zip")
Get-FileHash -LiteralPath (Join-Path $artifactRoot "$name.zip") -Algorithm SHA256
