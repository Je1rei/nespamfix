# Run in a fresh STA pwsh. No window, application startup, installed profile, SCM or network.
param([string]$Build='artifacts\motion-test')
$ErrorActionPreference='Stop'
Add-Type -AssemblyName PresentationFramework,PresentationCore,WindowsBase
$dir=(Resolve-Path $Build).Path
$asm=[Reflection.Assembly]::LoadFrom("$dir\Nespamfix.dll")
$app=[Windows.Application]::new()
foreach($part in 'NetFixPalette','NetFixTheme'){
    $rd=[Windows.ResourceDictionary]::new()
    $rd.set_Source([uri]"pack://application:,,,/Nespamfix;component/Themes/$part.xaml")
    $app.Resources.MergedDictionaries.Add($rd)
}
$xaml=Get-Content App.xaml -Raw
$from=$xaml.IndexOf('<Style x:Key="NfToolTip"')
$to=$xaml.IndexOf('</Style>',$xaml.IndexOf('<Style x:Key="NfToolTipBody"'))+8
$dict=[Windows.Markup.XamlReader]::Parse('<ResourceDictionary xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation" xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml">'+$xaml.Substring($from,$to-$from)+'</ResourceDictionary>')
$app.Resources.MergedDictionaries.Add($dict)
$flags=[Reflection.BindingFlags]'Instance,NonPublic'
$type=$asm.GetType('NetFix.ServicePanelMotion',$true)
$motion=[Activator]::CreateInstance($type,$true)
$move=$type.GetMethod('Move',$flags)
$measure=$type.GetMethod('VisibleWidth',$flags)
$offset=[Windows.Media.TranslateTransform]::new()
$panel=[Windows.Controls.Border]::new()
$panel.Width=360
$panel.RenderTransform=$offset
$panel.HorizontalAlignment='Right'
$panel.Background=[Windows.Media.Brushes]::Black
$size=[Windows.Size]::new(880,680)
$root=[Windows.Controls.Grid]::new()
[void]$root.Children.Add($panel)
$small=[Windows.Controls.Grid]::new()
$diag=[Activator]::CreateInstance($asm.GetType('NetFix.Views.ServerCheckView',$true))
$vpn=[Activator]::CreateInstance($asm.GetType('NetFix.Views.VpnSettingsPanel',$true),$true)
$panel.Child=$small
function Layout-Drawer {
    $root.Measure($size)
    $root.Arrange([Windows.Rect]::new($size))
    $root.UpdateLayout()
}
Layout-Drawer
function Get-Edge { $measure.Invoke($motion,@($panel,$offset)) }
function Move-Drawer($page,[double]$target,$animated=$true,$action=$null){
    $panel.Child=$page
    $move.Invoke($motion,@($panel,$offset,$page,$target,$animated,$action))
    Layout-Drawer
}
function Sample-Drawer([int]$ms) {
    $frame=[Windows.Threading.DispatcherFrame]::new()
    $timer=[Windows.Threading.DispatcherTimer]::new([Windows.Threading.DispatcherPriority]::Background)
    $timer.Interval=[TimeSpan]::FromMilliseconds(8)
    $samples=[Collections.Generic.List[object]]::new()
    $tick=[EventHandler]{
        $t=$clock.Elapsed.TotalMilliseconds
        $samples.Add([pscustomobject]@{Time=$t;Width=(Get-Edge)})
        if($t -ge $ms){$timer.Stop();$frame.Continue=$false}
    }
    $timer.add_Tick($tick)
    $timer.Start()
    [Windows.Threading.Dispatcher]::PushFrame($frame)
    $timer.remove_Tick($tick)
    return $samples
}
function Test-Drawer($page,[double]$target){
    $start=Get-Edge
    $clock=[Diagnostics.Stopwatch]::StartNew()
    Move-Drawer $page $target
    $samples=@(Sample-Drawer 390)
    $last=$start
    foreach($s in $samples){
        if(($s.Width-$last)*($target-$start) -lt -0.01){throw "Reversed $last -> $($s.Width)"}
        $last=$s.Width
    }
    $first=$samples.Where({[Math]::Abs($_.Width-$start) -gt .1},'First')[0]
    $end=$samples.Where({[Math]::Abs($_.Width-$target) -lt .01},'First')[0]
    if(!$end -or $panel.Width -ne $target -or $panel.Clip -or $offset.HasAnimatedProperties -or $offset.X -ne 0){throw "Incomplete $start to $target last=$last"}
    if(!$samples.Where({$_.Width -gt [math]::Min($target,$start) -and $_.Width -lt [math]::Max($target,$start)})){throw 'Skipped animation'}
    foreach($scale in 1.0,1.25,1.5){
        $bmp=[Windows.Media.Imaging.RenderTargetBitmap]::new(880*$scale,680*$scale,96*$scale,96*$scale,[Windows.Media.PixelFormats]::Pbgra32)
        $bmp.Render($root)
        $line=[byte[]]::new($bmp.PixelWidth*4)
        $bmp.CopyPixels([Windows.Int32Rect]::new(0,200*$scale,$bmp.PixelWidth,1),$line,$line.Length,0)
        $edge=[int]((880-$target)*$scale)
        if($line[4*($edge-2)+3] -ne 0 -or $line[4*($edge+2)+3] -ne 255 -or $line[-1] -ne 255){throw "Wrong rendered edge $target at scale $scale"}
    }
    "$start -> $target first=$([Math]::Round($first.Time))ms end=$([Math]::Round($end.Time))ms"
}
# Start the dispatcher and warm the sampler before timing the controls.
$clock=[Diagnostics.Stopwatch]::StartNew()
$null=Sample-Drawer 80
$diag.Measure([Windows.Size]::new(788,680))
$vpn.Measure([Windows.Size]::new(480,626))
foreach($pass in 1,2){
    Test-Drawer $diag 788
    Test-Drawer $small 360
    Test-Drawer $vpn 480
    Test-Drawer $small 360
}
$script:completed=0
$clock=[Diagnostics.Stopwatch]::StartNew()
Move-Drawer $diag 800 $true ([Action]{$script:completed++})
$null=Sample-Drawer 65
$before=Get-Edge
Move-Drawer $small 360
if([Math]::Abs((Get-Edge)-$before) -gt 1){throw 'Back jump'}
$null=Sample-Drawer 100
$before=Get-Edge
Move-Drawer $vpn 480
if([Math]::Abs((Get-Edge)-$before) -gt 1){throw 'Reopen jump'}
$null=Sample-Drawer 480
if($script:completed -or (Get-Edge) -ne 480 -or $panel.Clip){throw 'Stale completion'}
Move-Drawer $small 360 $false
Move-Drawer $diag 788 $false ([Action]{$script:completed++})
if($script:completed -ne 1 -or (Get-Edge) -ne 788 -or $offset.HasAnimatedProperties){throw 'Reduced motion'}
'PASS interruptions, stale completion and reduced motion'
