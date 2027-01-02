param([switch]$GuardOnly,[switch]$WithFixture,[switch]$RelayOnly)
$ErrorActionPreference='Stop'
$vswhere=Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$vs=& $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if(!$vs){throw 'Visual Studio C++ x64 required'}
$vc=Join-Path $vs 'VC\Auxiliary\Build\vcvars64.bat'
$out=Join-Path $PSScriptRoot '..\..\target\native402'
New-Item $out -ItemType Directory -Force | Out-Null
$out=(Resolve-Path $out).Path
$batch=Join-Path $out 'build.cmd'
$targets=@('Guard')
if($RelayOnly){$targets=@('Relay')}elseif(!$GuardOnly){$targets+='Relay'}
$lines=@('@echo off',"call ""$vc"" >nul",'if errorlevel 1 exit /b 1')
foreach($target in $targets){
 $lines+="cl /nologo /std:c++20 /utf-8 /EHsc /W4 /O2 /MT /Fo""$out\$target.obj"" /Fe""$out\Rust402$target.exe"" ""$PSScriptRoot\$target.cpp"""
 $lines+='if errorlevel 1 exit /b 1'
}
if($GuardOnly -and $WithFixture){
 $lines+="cl /nologo /std:c++20 /utf-8 /EHsc /W4 /O2 /MT /DNF_GUARD_FIXTURE /Fo""$out\GuardFixture.obj"" /Fe""$out\GuardFixture.exe"" ""$PSScriptRoot\Guard.cpp"""
 $lines+='if errorlevel 1 exit /b 1'
}elseif($WithFixture){
 $lines+="cl /nologo /std:c++20 /utf-8 /EHsc /W4 /O2 /MT /DLAB_SCOPED_EXCEPT_TEST /Fo""$out\RelayScoped.obj"" /Fe""$out\Rust402RelayScoped.exe"" ""$PSScriptRoot\Relay.cpp"""
 $lines+='if errorlevel 1 exit /b 1'
}
Set-Content -LiteralPath $batch -Value $lines -Encoding ascii
& cmd.exe /d /c $batch
if($LASTEXITCODE){throw 'Native build failed'}


if(!$GuardOnly -and !$RelayOnly){
    $go=(Get-Command go.exe -ErrorAction SilentlyContinue).Source
    if(!$go){
        $local=Join-Path $PSScriptRoot '..\..\..\..\tmp\nespamfix-xray-eval'
        $go=Join-Path $local 'toolchain-1273\go\bin\go.exe'
        if(!(Test-Path $go)){throw 'Go 1.25 or newer is required for the selected-app controller'}
    }
    $saved=$env:GOPATH,$env:GOCACHE,$env:GOPROXY
    Push-Location "$PSScriptRoot\binding"
    try {
        if($local){
            $env:GOPATH="$local\go-workspace"
            $env:GOCACHE="$local\go-cache"
        }
        $env:GOPROXY='off'
        & $go mod verify
        if($LASTEXITCODE){throw 'Check driver module cache'}
        & $go test -mod=readonly -buildvcs=false .
        if($LASTEXITCODE){throw 'Binding tests failed'}
        & $go build -mod=readonly -buildvcs=false -trimpath -o "$out\Rust402Binding.exe" .
        if($LASTEXITCODE){throw 'Binding build failed'}
    } finally {
        $env:GOPATH,$env:GOCACHE,$env:GOPROXY=$saved
        Pop-Location
    }
}
