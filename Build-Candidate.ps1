[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Zapret1,
    [Parameter(Mandatory)] [string] $Zapret2,
    [Parameter(Mandatory)] [string] $TelegramProxy,
    [Parameter(Mandatory)] [string] $XrayArchive,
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
if ((Get-FileHash -LiteralPath $XrayArchive -Algorithm SHA256).Hash -ne $xrayDigest) {
    throw "SHA-256 не совпадает: Xray $xrayVersion"
}
foreach ($component in $componentPaths) {
    $destination = Join-Path $fallback $component.Name
    if ((Resolve-Path -LiteralPath $component.Path).ProviderPath -ne $destination) {
        Copy-Item -LiteralPath $component.Path -Destination $destination -Force
    }
}

$artifactRoot = Join-Path $PSScriptRoot 'artifacts'
$name = 'Nespamfix-1.2.1-win-x64-candidate-' + (Get-Date -Format 'yyyyMMdd-HHmmss')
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

$project = Join-Path $PSScriptRoot 'NetFix.csproj'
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
Expand-Archive -LiteralPath $XrayArchive -DestinationPath $core
foreach ($file in 'LICENSE', 'NOTICE') {
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot $file) -Destination $output
}
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'Assets/Licenses') -Destination $output -Recurse
Compress-Archive -LiteralPath $output -DestinationPath (Join-Path $artifactRoot "$name.zip")
Get-FileHash -LiteralPath (Join-Path $artifactRoot "$name.zip") -Algorithm SHA256
