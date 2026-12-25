# Run in a new STA pwsh. Only a loopback UDP fixture, no live probes, settings or SCM calls.
param([string]$Build='artifacts\servers-preview')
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
function Save-View($view,$name,$height=680,$width=788) {
    $size=[Windows.Size]::new($width,$height)
    $view.Measure($size)
    $view.Arrange([Windows.Rect]::new($size))
    $view.UpdateLayout()
    $bmp=[Windows.Media.Imaging.RenderTargetBitmap]::new($width*1.5,$height*1.5,144,144,[Windows.Media.PixelFormats]::Pbgra32)
    $bmp.Render($view)
    $png=[Windows.Media.Imaging.PngBitmapEncoder]::new()
    $png.Frames.Add([Windows.Media.Imaging.BitmapFrame]::Create($bmp))
    $stream=[IO.File]::Create("$dir\$name.png")
    try {$png.Save($stream)} finally {$stream.Dispose()}
}
$static=[Reflection.BindingFlags]'Static,NonPublic'
$instance=[Reflection.BindingFlags]'Instance,NonPublic'
function ServiceType($name) { $asm.GetType("NetFix.Services.$name",$true) }
$diag=ServiceType 'ServerDiagnostics'
$row=ServiceType 'ServerResult'
$report=ServiceType 'ServerReport'
$pref=ServiceType 'SteamPreference'
$mode=ServiceType 'SteamMode'
$viewType=$asm.GetType('NetFix.Views.ServerCheckView',$true)
function New-Fixture([string[]]$failures){
    $list=[Collections.Generic.List[object]]::new()
    function Add-Row($key,$group,$label,$hostName) {
        $ok=$key -notin $failures
        $text=if($ok -and $key -like 'site:https://speed.cloudflare.com/*'){'38,6 Мбит/с · 256 КБ'}elseif($ok -and $group -eq 'Epic Games'){'HTTPS доступен · 82 мс'}elseif($ok){'Доступен · 82 мс'}else{'Не удалось установить соединение'}
        $list.Add($row.GetConstructors()[0].Invoke(@($key,$group,$label,$hostName,$ok,$text)))
    }
    foreach($item in (ServiceType 'SteamScan').GetMethod('CatalogRows',$static).Invoke($null,@())){
        Add-Row $item.Key $item.Group $item.Label $item.Host
    }
    foreach($site in $diag.GetField('Sites',$static).GetValue($null)){
        Add-Row "site:$($site.Url)" ($diag.GetMethod('Group',$static).Invoke($null,@($site.Name))) $site.Name ([uri]$site.Url).Host
    }
    foreach($ip in $diag.GetField('Dns',$static).GetValue($null)){Add-Row "ping:$ip" 'Отклик DNS' $ip 'ICMP'}
    $items=[Array]::CreateInstance($row,$list.Count)
    for($i=0;$i -lt $items.Length;$i++){$items[$i]=$list[$i]}
    $report.GetConstructors()[0].Invoke(@($items,'fixture',[DateTimeOffset]::Parse('2026-12-23T20:15:00+03:00')))
}
$before=New-Fixture @('CommunityStyles','CommunityScript')
$after=New-Fixture @()
$policy=ServiceType 'PublicProbeValidation'
function Test-Response($name,$code,$expected,$type='text/html',$data='',$redirect=$null,$azure=$false) {
    $target=$diag.GetField('Sites',$static).GetValue($null).Where({$_.Name -eq $name})[0]
    if(!$target){throw "Missing target $name"}
    $response=[Net.Http.HttpResponseMessage]::new([Net.HttpStatusCode]$code)
    try{
        if ($data -is [string]){$data=[Text.Encoding]::UTF8.GetBytes($data)}
        $response.Content=[Net.Http.ByteArrayContent]::new($data)
        $response.Content.Headers.ContentType=[Net.Http.Headers.MediaTypeHeaderValue]::new($type)
        if($redirect){$response.Headers.Location=[uri]$redirect}
        if($azure){$response.Headers.Add('x-ms-request-id','fixture')}
        $actual=$policy.GetMethod('AcceptAsync',$static).Invoke($null,@($target.PSObject.BaseObject,$response,[Threading.CancellationToken]::None)).GetAwaiter().GetResult()
        if($expected -ne $actual){throw "Unexpected response verdict for $name $code"}
    } finally {$response.Dispose()}
}
Test-Response 'Steam · Веб-чат' 302 $true -redirect 'https://steamcommunity.com/login/home/?goto=/chat/'
Test-Response 'Steam · Веб-чат' 302 $false -redirect 'https://example.com/login/'
Test-Response 'Steam · Торговая площадка' 200 $false -data ('blocked'*300)
Test-Response 'Steam · Торговая площадка' 200 $true -data ('https://community.steamstatic.com/'*50)
Test-Response 'Steam · Облако во Франкфурте' 403 $false
Test-Response 'Steam · Облако во Франкфурте' 403 $true -azure $true
Test-Response 'Discord · API' 200 $true 'application/json' '{"url":"wss://gateway.discord.gg"}'
Test-Response 'Discord · API' 200 $false 'application/json' '{"url":"wss://example.org"}'
Test-Response 'Discord · API' 200 $false 'application/json' '<html>'
Test-Response 'Discord · аватары' 200 $false 'image/png' ('blocked'*100)
Test-Response 'Discord · аватары' 200 $true 'image/png' ([byte[]](@(137,80,78,71,13,10,26,10)+@(0)*512))
$jpeg=[byte[]](@(255,216,255)+@(1)*512+@(255,217))
foreach($label in 'YouTube · миниатюры','YouTube · Превью видео'){
    Test-Response $label 200 $true 'image/jpeg' $jpeg
    Test-Response $label 200 $false 'image/jpeg' ([byte[]]$jpeg[0..512])
    Test-Response $label 200 $false 'text/html' $jpeg
}
Test-Response 'YouTube · соединение' 204 $true
Test-Response 'YouTube · соединение' 200 $false
Test-Response 'Epic Games · Онлайн-сервисы' 404 $true
Test-Response 'Epic Games · Онлайн-сервисы' 503 $false
Test-Response 'Facebook' 200 $false -data ('denied'*300)
Test-Response 'Facebook' 302 $false -redirect 'https://www.facebook.com.example.org/'
Test-Response 'Facebook' 302 $true -redirect 'https://www.facebook.com/login/'
Test-Response 'Facebook' 200 $true -data ('https://static.xx.fbcdn.net/test'*64)
foreach($stage in 'queued','deadline','process','http','connect','tls'){
    $fields="[STEAM] Avatars FAIL 000 0 0 -1 1 $stage".Split(' ')
    if((ServiceType 'SteamScan').GetMethod('IsMeasured',$static).Invoke($null,(,$fields)) -ne ($stage -in 'http','connect','tls')){throw "Stage $stage"}
}
$incomplete=New-Fixture @('CommunityStyles')
$row.GetProperty('Measured',$instance).SetValue($incomplete.Results[0],$false)
$duplicate=New-Fixture @('CommunityStyles')
$duplicate.Results[0]=$duplicate.Results[1]
$siteType=ServiceType 'SiteProbe'
$tgWeb=$siteType.GetField('Telegram').GetValue($null)
if($siteType.GetField('Core').GetValue($null) -contains $tgWeb -or $tgWeb.Name -ne 'Telegram Web'){
    throw 'Telegram Web must not trigger Zapret auto-repair'
}
$tgKeys=@($after.Results.Where({$_.Group -eq 'Telegram'}).Key)
if($tgKeys.Count -ne 7 -or @($tgKeys.Where({$_ -notlike 'site:tgws://localhost/*'})).Count -or
    $after.Results.Count -ne 113){throw 'Unexpected diagnostic catalog or Telegram outside TGWS'}
$methods=(ServiceType 'SteamRules').GetProperty('CommunityCount',$static).GetValue($null)
if($methods -ne 12 -or @($after.Results.Where({$_.Group -eq 'Epic Games'})).Count -ne 11){throw 'Missing Epic targets or method variants'}
$legacy=(ServiceType 'DiagnosticProfiles').GetMethod('Decode',$static).Invoke($null,@('web.telegram.org=2;i.ytimg.com=1;t.me=3'))
if($legacy.Count -ne 1 -or $legacy['i.ytimg.com'] -ne 1){throw 'Legacy Telegram rule migration'}
$gameDown=New-Fixture @('site:stun://stun.cloudflare.com:3478')
foreach($data in $incomplete,$duplicate,$gameDown,(New-Fixture $tgKeys),(New-Fixture @('S3Transfer'))){
    if($report.GetProperty('CanOptimize',$instance).GetValue($data)){throw 'Invalid optimization trigger'}
}
if(!$report.GetMethod('Improves',$instance).Invoke($gameDown,@($before))){throw 'Game failure affected Steam'}
"Passed offline HTTP, incomplete report and advisory checks."
$regression=New-Fixture @('Avatars')
$improves=$report.GetMethod('Improves',$instance)
if(!$improves.Invoke($after,@($before)) -or $improves.Invoke($regression,@($before))){throw 'Regression guard failed'}
$variants=@($pref.GetMethod('Options',$static).Invoke($null,@($before,[enum]::Parse($mode,'Media'),$pref.GetConstructors()[0].Invoke(@([enum]::Parse($mode,'Off'),0)))))
if($variants.Count -ne ($methods-1)){throw "Unexpected variant count $($variants.Count)"}
$display=$viewType.GetMethod('Display',$instance)
function New-Page($data,$message,$delta,$baseline=$null){
    $page=[Activator]::CreateInstance($viewType)
    [void]$display.Invoke($page,@($data,'general (ALT4)',$message,$delta,$baseline))
    return $page
}
$sampleOnly=New-Fixture @('S3Transfer')
$samplePage=New-Page $sampleOnly $null 0
if($samplePage.FindName('Trial').Content -ne 'Оптимизировать стратегию' -or $samplePage.FindName('Action').Content -ne 'Проверить заново' -or
    $report.GetProperty('CanCompareCloud',$instance).GetValue($incomplete) -or
    !$improves.Invoke($sampleOnly,@($before))){throw 'Cloud sample incorrectly applied as a rule'}
if((New-Page (New-Fixture $tgKeys) $null 0).FindName('Action').Content -ne 'Проверить заново'){throw 'Cannot tune Telegram via Zapret'}
$page=New-Page $before $null 0
Save-View $page 'before'
$first=$page.FindName('SteamRows').Children[0]
$first.RaiseEvent([Windows.RoutedEventArgs]::new([Windows.Controls.Button]::ClickEvent))
Save-View $page 'details'
$done=New-Page $after 'Правила сохранены для этой сети и стратегии. Steam · медиа.' 3
[void]$viewType.GetMethod('ShowUndo',$instance).Invoke($done,@($true))
Save-View $done 'after'
$targets=ServiceType 'DiagnosticTargets'
$addresses=[Net.IPAddress[]]@('::1','::2','::3','::4','127.0.0.1','::1')
$orderedAddresses=$targets.GetMethod('OrderAddresses',$static).Invoke($null,(,$addresses))
if($orderedAddresses.Length -ne 5 -or $orderedAddresses[0].ToString() -ne '::1' -or $orderedAddresses[1].ToString() -ne '127.0.0.1'){throw 'IPv4 fallback lost or duplicate endpoints'}
$quickKeys=$targets.GetField('Quick',$static).GetValue($null)
if(!$quickKeys.Contains('site:tgws://localhost/2') -or $quickKeys.Count -ne 24){throw 'Quick Telegram check'}
$quickItems=[Array]::CreateInstance($row,$quickKeys.Count)
$j=0
foreach($r in $before.Results){if($quickKeys.Contains($r.Key)){$quickItems[$j++]=$r}}
if($j -ne $quickKeys.Count){throw "Quick catalog mismatch $j"}
$short=$report.GetConstructors()[0].Invoke(@($quickItems,'fixture',$before.Time))
$report.GetProperty('Quick',$instance).SetValue($short,$true)
if(!$report.GetProperty('Complete',$instance).GetValue($short) -or $improves.Invoke($after,@($short))){throw 'Mixed scope accepted'}
$mini=New-Page $short $null 0
Save-View $mini 'quick'
Save-View (New-Page $short $null 0) 'compact' 680 360
$full=New-Page (New-Fixture @('CommunityStyles','CommunityScript','site:https://gateway.discord.gg/?v=10&encoding=json')) $null 0
Save-View $full 'full'
$full.FindName('SiteRows').Children[0].RaiseEvent([Windows.RoutedEventArgs]::new([Windows.Controls.Button]::ClickEvent))
Save-View $full 'websocket' 1080
$gamePage=New-Page $after $null 0
$gamePage.FindName('SiteRows').Children[0].RaiseEvent([Windows.RoutedEventArgs]::new([Windows.Controls.Button]::ClickEvent))
$gamePage.FindName('Scroll').ScrollToEnd()
Save-View $gamePage 'launcher'
$ui=[IO.File]::ReadAllText((Resolve-Path MainWindow.xaml))
$start=$ui.LastIndexOf('<TextBlock Text="НАСТРОЙКИ"', $ui.IndexOf('x:Name="ExtraFeaturesBtn"'))
$end=$ui.IndexOf('</Border>',$ui.IndexOf('x:Name="TestConfigsBtn"'))+9
$fragment=$ui.Substring($start,$end-$start) -replace ' (Click|WindowChrome.IsHitTestVisibleInChrome)="[^"]+"',''
$markup='<StackPanel xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation" xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml" Background="{DynamicResource BrushBackground}"><StackPanel Margin="16,0,16,14">'+$fragment+'</StackPanel></StackPanel>'
$menu=[Windows.Markup.XamlReader]::Parse($markup)
Save-View $menu 'menu' 250
"Passed offline fixtures. $($after.Results.Length) probes. Rendered menu, before, details, after."
$planType=ServiceType 'SteamTrialPlan'
$off=[enum]::Parse($mode,'Off')
$media=[enum]::Parse($mode,'Media')
$normal=$pref.GetConstructors()[0].Invoke(@($off,0))
function Plan($start,$selected){
    $planType.GetConstructors($instance)[0].Invoke(@($start,$selected,$normal))
}
function Property($plan,$key){$plan.GetType().GetProperty($key,$instance).GetValue($plan)}
$confirm=$row.GetMethod('Confirm',$instance)
$unstableReport=New-Fixture @('CommunityStyles','S3Transfer')
foreach($targetKey in 'CommunityStyles','S3Transfer'){
    $failure=$unstableReport.Results.Where({$_.Key -eq $targetKey})[0]
    $pass=$after.Results.Where({$_.Key -eq $targetKey})[0]
    $mixedRow=$confirm.Invoke($failure,@($pass.PSObject.BaseObject))
    $reverse=$confirm.Invoke($pass,@($failure.PSObject.BaseObject))
    $bothBad=$confirm.Invoke($failure,@($failure.PSObject.BaseObject))
    $bothGood=$confirm.Invoke($pass,@($pass.PSObject.BaseObject))
    foreach($r in $mixedRow,$reverse){
        if($r.Ok -or !(Property $r 'Unstable') -or (Property $r 'Retryable') -or $r.Detail -notmatch '2-я попытка'){throw 'Mixed probes must stay separate from wins and failures'}
    }
    if((Property $mixedRow 'FirstOk') -ne $false -or (Property $reverse 'FirstOk') -ne $true -or
        $bothBad.Ok -or (Property $bothBad 'Unstable') -or !$bothGood.Ok -or (Property $bothGood 'Unstable')){throw 'Wrong confirmation state'}
    $unstableReport.Results[[Array]::IndexOf($unstableReport.Results,$failure)]=$mixedRow
}
if((Property $unstableReport 'CanRunTrials') -or $improves.Invoke($after,@($unstableReport)) -or (Property $unstableReport 'Passed') -ne 107){throw 'Unstable address enabled tuning or credited a win'}
$mixedView=New-Page $unstableReport $null 0
if($mixedView.FindName('Stability').Text -notlike '*Нестабильно 2*' -or $mixedView.FindName('Trial').IsEnabled){throw 'Missing unstable summary'}
$mixedView.FindName('SteamRows').Children[0].RaiseEvent([Windows.RoutedEventArgs]::new([Windows.Controls.Button]::ClickEvent))
Save-View $mixedView 'unstable'
Save-View $mixedView 'unstable-narrow' 680 360
$steamCheck=$asm.GetType('NetFix.Services.ExperimentalStrategyScan+Check',$true)
$retryCheck=$steamCheck.GetConstructors()[0].Invoke(@('Steam',1,$true,$null,'HTTP 200','CommunityStyles'))
$steamCheck.GetProperty('SteamFirstFailure',$instance).SetValue($retryCheck,'Время ожидания истекло')
$steamRetry=(ServiceType 'SteamScan').GetMethod('DescribeResult',$static).Invoke($null,@($retryCheck))
if($steamRetry.Ok -or !(Property $steamRetry 'Unstable') -or $steamRetry.Detail -notmatch 'истекло'){throw 'Steam retry was counted as stable'}
$retryCheck.Measured=$false
$deadline=(ServiceType 'SteamScan').GetMethod('DescribeResult',$static).Invoke($null,@($retryCheck))
if((Property $deadline 'Measured') -or (Property $deadline 'Unstable') -or $deadline.Ok){throw 'Incomplete retry counted as measured'}
'Passed transient retries, reverse order, double failure, incomplete Steam and unstable Cloud checks.'
$plan=Plan $before $media
$record=$planType.GetMethod('Record',$instance)
$canSave=$planType.GetMethod('CanSave',$instance)
[void]$record.Invoke($plan,@(0,$regression))
if ((Property $plan 'Winner') -or $canSave.Invoke($plan,@($after))) { throw 'Accepted an unrelated regression' }
[void]$record.Invoke($plan,@(1,$after))
if ((Property $plan 'Winner').Community -ne 2 -or !$canSave.Invoke($plan,@($after)) -or $canSave.Invoke($plan,@($before))) { throw 'Failed second confirmation' }
# Run the same in-memory profile expansion as old generated BATs and the trial worker.
$wsType=ServiceType 'ZapretYoutubeWs'
$addWs=$wsType.GetMethod('ApplyGenerated',$static)
$wsRoot=[IO.Path]::Combine($dir,'ws-fixture-'+[guid]::NewGuid().ToString('N'))
$utils=Join-Path $wsRoot 'utils'
[void][IO.Directory]::CreateDirectory($utils)
$serviceBat=Join-Path $wsRoot 'service.bat'
$wsFlag=Join-Path $utils 'youtube_ws.enabled'
try{
    $original='--wf-tcp-out=443 --lua-init=@zapret-antidpi.lua --filter-tcp=443 --hostlist-domains=discord.com,www.youtube.com --payload=tls_client_hello'
    if($addWs.Invoke($null,@($original,$wsRoot)) -ne $original){throw 'Unsupported WS must be left alone'}
    [IO.File]::WriteAllText($serviceBat,':youtube_ws_status')
    if ($wsType::GetMode($wsRoot) -ne 'ws-disorder') { throw 'Default YouTube mode changed' }
    foreach($wsMode in 'disabled','ws-disorder','ws-disorder2','ws-fake','nf-fake-4k'){
        if(!$wsType::SetMode($wsRoot,$wsMode) -or $wsType::GetMode($wsRoot) -ne $wsMode){throw "WS round trip failed $wsMode"}
        $legacyYT='--wf-tcp-out=443 --filter-tcp=443 --filter-l7=tls --hostlist-domains=www.youtube.com,discord.com --payload=tls_client_hello --lua-desync=multisplit:pos=1'
        $expandedYT=$addWs.Invoke($null,@($legacyYT,$wsRoot))
        if(!$expandedYT.Contains('--hostlist-domains=www.youtube.com,discord.com,i.ytimg.com ') -or
            $addWs.Invoke($null,@($expandedYT,$wsRoot)) -ne $expandedYT){throw "Missing or duplicate legacy thumbnails $wsMode"}
        $splitYT=$legacyYT+' --new --filter-tcp=443 --filter-l7=tls --hostlist-domains=i.ytimg.com --payload=tls_client_hello --lua-desync=multisplit:pos=2'
        if(!$addWs.Invoke($null,@($splitYT,$wsRoot)).EndsWith($splitYT.Substring($splitYT.IndexOf('--filter-tcp=')))){throw 'Existing separate thumbnail rule changed'}
        $other=$original.Replace('www.youtube.com','notyoutube.com')
        if($addWs.Invoke($null,@($other,$wsRoot)) -ne $other){throw 'WS enabled on unrelated host'}
        $expanded=$addWs.Invoke($null,@($original,$wsRoot))
        if($wsMode -eq 'disabled'){
            if($expanded.Contains('GooglevideoWS') -or $expanded.Contains('wssize') -or
                !$expanded.Contains('--hostlist-domains=googlevideo.com ') -or
                $addWs.Invoke($null,@($expanded,$wsRoot)) -ne $expanded){throw 'Normal CDN rule or WS opt out ignored'}
            $ownVideo=$original.Replace('discord.com,www.youtube.com','googlevideo.com,www.youtube.com')
            if($addWs.Invoke($null,@($ownVideo,$wsRoot)) -ne $ownVideo){throw 'Existing CDN rule overwritten'}
            continue
        }
        if($wsMode -eq 'ws-fake') {
            $fakeProfile=$expanded
            if(!$expanded.Contains('wssize_compensate ') -or !$expanded.Contains('wsize=1:scale=1 ')){throw 'Classic Fake changed'}
        }
        if($wsMode -eq 'nf-fake-4k') {
            $expected=$fakeProfile.Replace(' --lua-desync=wssize_compensate ', ' ').Replace('wssize:wsize=1:scale=1 ', 'wssize:wsize=1 ')
            if($expanded -ne $expected -or (Get-Content $wsFlag)[0] -ne 'mode=ws-fake'){throw '4K profile or legacy fallback failed'}
            $stock=$wsType::BuildArguments($wsRoot)
            if(!$expanded.Contains($stock.Item2) -or $stock.Item2.Contains('wssize_compensate')){throw 'Stock and generated 4K differ'}
        }
        if(!$expanded.Contains('--hostlist-exclude-domains=redirector.googlevideo.com ') -or
           $expanded.IndexOf('--name=YouTubeRedirect ') -lt 0 -or
           $expanded.IndexOf('--name=YouTubeRedirect ') -gt $expanded.IndexOf('--name=GooglevideoWS ') -or
           !$expanded.EndsWith('--filter-tcp=443 --hostlist-domains=discord.com,www.youtube.com --payload=tls_client_hello') -or
           $addWs.Invoke($null,@($expanded,$wsRoot)) -ne $expanded){throw "Generated WS placement or idempotency failed $wsMode"}
    }
    [IO.File]::WriteAllText($serviceBat,":youtube_ws_status`r`n"+'set "YoutubeWSProfile=--name=Custom --new"')
    if($wsType::GetMode($wsRoot) -ne 'ws-fake' -or 'nf-fake-4k' -in $wsType::GetModes($wsRoot).Name){throw 'Custom WS profile must keep upstream Fake'}
    [IO.File]::WriteAllText($serviceBat,':youtube_ws_status')
    if(!$wsType::SetMode($wsRoot,'ws-fake') -or $wsType::GetMode($wsRoot) -ne 'ws-fake' -or
       (Get-Content $wsFlag -Raw).Contains('nespamfix-window')){throw '4K flag survived opt-out'}
}finally{
    [IO.File]::Delete($wsFlag)
    [IO.File]::Delete($serviceBat)
    [IO.Directory]::Delete($utils)
    [IO.Directory]::Delete($wsRoot)
}
'Passed YouTube WS modes, redirector isolation, generated strategy and opt-out checks.'
$demoPath=[IO.Path]::Combine($dir,'fixture-'+[guid]::NewGuid().ToString('N')+'.json')
try {
    [void]$pref.GetMethod('Write',$static).Invoke($null,@($demoPath,(Property $plan 'Winner')))
    $saved=$pref.GetMethod('Read',$static).Invoke($null,@($demoPath))
    if ($saved.Community -ne 2) {throw 'Preference did not round-trip'}
    $stock='--wf-tcp-out=443 --lua-init=@zapret-antidpi.lua --template=i --new --template=h --new --name="Domain TLS" --filter-tcp=443'
    $applyStock=$pref.GetMethod('ApplyStock',$static)
    foreach ($testMode in $false,$true) {
        foreach ($selected in 'All','Media','Cloud','Off') {
            $cmd=$applyStock.Invoke($null,@($stock,[enum]::Parse($mode,$selected),$testMode,$demoPath,$null))
            if ($cmd.Contains('multidisorder:pos=sniext+4') -ne ($selected -in 'All','Media') -or
                $cmd.Contains('SteamCloudDUB') -ne ($selected -in 'All','Cloud') -or
                $cmd.Contains('amazon-ssm-') -ne ($testMode -and $selected -in 'All','Cloud')) {
                throw "Stored option missing or wrong mode $selected test=$testMode"
            }
        }
    }
    $temporary=$applyStock.Invoke($null,@($stock,$media,$false,$demoPath,$normal))
    if (!$temporary.Contains('multidisorder:pos=1,midsld') -or $pref.GetMethod('Read',$static).Invoke($null,@($demoPath)).Community -ne 2) {
        throw 'Trial modified saved strategy'
    }
    [IO.File]::WriteAllText($demoPath,'{"Community":77}')
    if ($pref.GetMethod('Read',$static).Invoke($null,@($demoPath))) {throw 'Invalid preference accepted'}
} finally {[IO.File]::Delete($demoPath)}
$mixed=New-Fixture @('CommunityStyles','CommunityScript','CloudS3')
$trial=Plan $mixed $off
[void]$record.Invoke($trial,@(0,$before))
if((Property $trial 'Mode').ToString() -ne 'All' -or (Property $trial 'Count') -ne $methods) {throw 'Mixed mode selection failed'}
[void]$record.Invoke($trial,@(1,$after))
if(!$canSave.Invoke($trial,@($after)) -or $canSave.Invoke($trial,@($before))){throw 'Mixed mode regression'}
$nochange=Plan $after $off
if((Property $nochange 'Count') -ne 0){throw 'Attempted unnecessary configuration change'}
$partial=Plan $before $media
[void]$record.Invoke($partial,@(0,(New-Fixture @('CommunityScript'))))
if(Property $partial 'Winner'){throw 'Only one community resource recovered'}
$fb='site:https://www.facebook.com'
$yt='site:https://redirector.googlevideo.com'
$both=New-Fixture @($fb,$yt)
$sites=Plan $both $off
$social=New-Fixture @($fb,'site:https://www.instagram.com','site:https://web.whatsapp.com','site:https://x.com')
if((Property $social 'Scored') -ne 109 -or (Property $social 'Passed') -ne 109 -or !(Property $social 'Complete') -or
    !$improves.Invoke($social,@($before)) -or $improves.Invoke($after,@($social))){throw 'Optional probes changed main score or comparison'}
$socialPage=New-Page $social $null 0
if($socialPage.FindName('Percent').Text -ne '100%' -or $socialPage.FindName('OptionalCount').Text -ne '0 из 4' -or
    $socialPage.FindName('SiteCount').Text -ne '69 из 69' -or $socialPage.FindName('OptionalHint').Text -notmatch 'VPN' -or
    $mini.FindName('OptionalBlock').Visibility -ne 'Collapsed' -or $socialPage.FindName('Trial').IsEnabled){throw 'Optional UI or quick mode'}
Save-View $socialPage 'optional' 820
Save-View $socialPage 'optional-narrow' 680 360
if((New-Page $after $null 0).FindName('OptionalHint').Text -match 'VPN'){throw 'Suggested VPN when all optional sites work'}
if((Property (Plan $social $off) 'Count') -ne 0 -or $report.GetProperty('CanOptimize',$instance).GetValue($social)){throw 'Social sites triggered tuning'}
if((Property $sites 'Count') -ne $methods){throw 'Wrong video variant count'}
[void]$record.Invoke($sites,@(0,(New-Fixture @($yt))))
if(Property $sites 'Winner'){throw 'Facebook recovery selected a video rule'}
[void]$record.Invoke($sites,@(1,$after))
if(!$canSave.Invoke($sites,@($social))){throw 'Optional site vetoed YouTube'}
$choice=Property $sites 'Winner'
if(!$choice -or (Property $sites 'Mode') -ne $off -or !$canSave.Invoke($sites,@($after)) -or $canSave.Invoke($sites,@($both))){throw 'Independent sites did not confirm'}
if(!$canSave.Invoke($sites,@((New-Fixture @('site:https://www.instagram.com','site:https://web.whatsapp.com'))))){throw 'Optional site veto'}
try {
    [void]$pref.GetMethod('Write',$static).Invoke($null,@($demoPath,$choice))
    $withVideo=$stock.Replace('--name="Domain TLS"','--name="Youtube" --filter-tcp=443 --new --name="Domain TLS"')
    $cmd=$applyStock.Invoke($null,@($withVideo,$off,$false,$demoPath,$null))
    if($cmd.Contains('facebook.com') -or $cmd.Contains('instagram.com') -or !$cmd.Contains('--hostlist-domains=redirector.googlevideo.com ') -or
       $cmd.IndexOf('--name=YouTubeRedirect') -gt $cmd.IndexOf('--name="Youtube"') -or $cmd.Contains('SteamImages')){throw 'Wrong target or priority'}
    $ws=$withVideo.Replace('--name="Youtube"','--name=GooglevideoWS --filter-tcp=443 --hostlist-domains=googlevideo.com --new --name="Youtube"')
    $ordered=$applyStock.Invoke($null,@($ws,$off,$false,$demoPath,$null))
    if($ordered.IndexOf('--name=YouTubeRedirect') -lt 0 -or $ordered.IndexOf('--name=YouTubeRedirect') -gt $ordered.IndexOf('--name=GooglevideoWS')){throw 'Stock WS profile shadows video rule'}
    [IO.File]::WriteAllText($demoPath,'{"Facebook":3,"Video":2,"Community":1}')
    $legacyCmd=$applyStock.Invoke($null,@($withVideo,$media,$false,$demoPath,$null))
    if($legacyCmd.Contains('facebook.com') -or !$legacyCmd.Contains('YouTubeRedirect') -or !$legacyCmd.Contains('SteamCommunityFastly')){throw 'Legacy profile migration failed'}
    [IO.File]::WriteAllText($demoPath,'{"Video":-1}')
    if($pref.GetMethod('Read',$static).Invoke($null,@($demoPath))){throw 'Invalid site rule accepted'}
} finally {[IO.File]::Delete($demoPath)}
"Passed independent site retries, priority, optional services and partial Steam recovery checks."
$profileType=ServiceType 'DiagnosticProfiles'
$gateway='site:https://gateway.discord.gg/?v=10&encoding=json'
$store='site:https://store.epicgames.com/'
$two=New-Fixture @($gateway,$store)
$trialWeb=Plan $two $off
if ((Property $trialWeb 'Count') -ne (2*$methods)){throw 'Wrong number of host methods'}
$at=$planType.GetMethod('At',$instance)
$roundType=ServiceType 'TrialRounds'
function Assert-TrialRounds([string]$sequence,[bool]$expected) {
    $rounds=[Activator]::CreateInstance($roundType)
    foreach($code in $sequence.ToCharArray()){
        $args2=[object[]]::new(2)
        $args2[0]=[string[]]@()
        if($code -eq '-'){ $args2[1]='Тайм-аут' }else{$args2[0]=[string[]]@([string]$code)}
        $roundType.GetMethod('Add',$instance).Invoke($rounds,$args2)
    }
    if(!(Property $rounds 'Finished') -or (Property $rounds 'Confirmed') -ne $expected -or (Property $rounds 'Count') -ne $sequence.Length){throw "Wrong outcome for $sequence"}
}
Assert-TrialRounds '-AA' $true
Assert-TrialRounds 'A-A' $true
Assert-TrialRounds 'AA' $true
Assert-TrialRounds '---' $false
Assert-TrialRounds 'A-B' $false
Assert-TrialRounds '--A' $false
$consider=$planType.GetMethod('ConsiderCloud',$instance)
$stable=[Activator]::CreateInstance($roundType)
$mixedCloud=[Activator]::CreateInstance($roundType)
$cloudMode=[enum]::Parse($mode,'Cloud')
$allMode=[enum]::Parse($mode,'All')
$baselineProfile=$pref.GetConstructors()[0].Invoke(@($media,2))
$baselineProfile.Sites='store.epicgames.com=2'
$baselineProfile.Video=2
$cloudPlan=$planType.GetConstructors($instance)[0].Invoke(@($sampleOnly,$allMode,$baselineProfile))
function Add-CloudRound($rounds,[bool]$ok) {
    $args2=[object[]]::new(2)
    $args2[0]=[string[]]@()
    if($ok){$args2[0]=[string[]]@('Cloud')}else{$args2[1]='Тайм-аут'}
    $roundType.GetMethod('Add',$instance).Invoke($rounds,$args2)
}
Add-CloudRound $stable $true
if($consider.Invoke($cloudPlan,@($stable))){throw 'First Cloud result was enough to save'}
foreach($attempt in $true,$false,$true){Add-CloudRound $mixedCloud $attempt}
if($consider.Invoke($cloudPlan,@($mixedCloud))){throw 'Unstable 2/3 persisted'}
Add-CloudRound $stable $true
if(!$consider.Invoke($cloudPlan,@($stable)) -or !$canSave.Invoke($cloudPlan,@($after))){throw 'Stable Cloud 1 was not accepted'}
$recheckCloud=$planType.GetMethod('CanRecheckCloud',$instance)
$temporaryLoss=New-Fixture @('site:https://example.com/','site:https://cdnjs.cloudflare.com')
if(!$recheckCloud.Invoke($cloudPlan,@($temporaryLoss,1)) -or $recheckCloud.Invoke($cloudPlan,@($temporaryLoss,3)) -or
    $recheckCloud.Invoke($cloudPlan,@($sampleOnly,1)) -or $recheckCloud.Invoke($cloudPlan,@($regression,1)) -or
    $canSave.Invoke($cloudPlan,@($temporaryLoss))){throw 'Unsafe or unbounded full Cloud retry'}
foreach($badReport in $sampleOnly,$regression,$incomplete,(New-Fixture @('CloudS3')),(New-Fixture @('CloudAzureSweden'))){
    if($canSave.Invoke($cloudPlan,@($badReport))){throw 'Missing transfer, partial or regressed result saved'}
}
$confirmed=Property $cloudPlan 'Winner'
if(!$confirmed.CloudTransfer -or $confirmed.Alternate -ne $media -or $confirmed.Community -ne 2 -or $confirmed.Sites -ne $baselineProfile.Sites -or $confirmed.Video -ne 2){throw 'Existing preference lost'}
try{
    $pref.GetMethod('Write',$static).Invoke($null,@($demoPath,$confirmed))
    foreach($selected in $off,$media,$cloudMode,$allMode){
        $cmd=$applyStock.Invoke($null,@($stock,$selected,$false,$demoPath,$null))
        if($cmd.Contains('amazon-ssm-') -ne $selected.HasFlag($cloudMode) -or !$cmd.Contains('store.epicgames.com')){throw "Profile after restart: $selected"}
    }
    $already=$planType.GetConstructors($instance)[0].Invoke(@($sampleOnly,$allMode,$confirmed))
    if($consider.Invoke($already,@($stable))){throw 'Already active Cloud saved twice'}
    $pref.GetMethod('Write',$static).Invoke($null,@($demoPath,$baselineProfile))
    if($applyStock.Invoke($null,@($stock,$allMode,$false,$demoPath,$null)).Contains('amazon-ssm-')){throw 'Undo failed to restore previous Cloud rule'}
}finally{[IO.File]::Delete($demoPath)}
'Passed Cloud 1 stability, final confirmation, regression, preserved modes, reload and rollback.'
$rememberedWeb=Plan $two $off
$hint=$pref.GetConstructors()[0].Invoke(@($off,0))
$hint.Sites='store.epicgames.com=4'
$planType.GetMethod('Prefer',$instance).Invoke($rememberedWeb,@($hint))
if($at.Invoke($rememberedWeb,@(0)).Item2.Sites -ne $hint.Sites){throw 'Remembered host method missing from first slot'}
$evaluate=$planType.GetMethod('Improvements',$instance)
if($evaluate.Invoke($rememberedWeb,@(0,$regression)).Length -or $evaluate.Invoke($rememberedWeb,@(0,(New-Fixture @($store)))).Length){throw 'Non-target recovery or regression counted'}
if(!$evaluate.Invoke($rememberedWeb,@(0,(New-Fixture @($gateway)))).Length -or (Property $rememberedWeb 'Winner')){throw 'Scoring must not advance plan'}
$epicPair=Plan (New-Fixture @($store,'site:https://www.epicgames.com/id/login')) $off
$planType.GetMethod('Prefer',$instance).Invoke($epicPair,@($hint))
[void]$record.Invoke($epicPair,@(0,(New-Fixture @('site:https://www.epicgames.com/id/login'))))
if($at.Invoke($epicPair,@(1)).Item2.Sites -notmatch 'www.epicgames.com=4'){throw 'Confirmed method lost after reordering'}
'Passed repeated trials, target confirmation, rejection and method ranking.'
$firstChoice=$at.Invoke($trialWeb,@(0)).Item2
$focus=$profileType.GetMethod('Focus',$static).Invoke($null,@($two,$normal,$firstChoice))
if(!$focus.Contains($gateway) -or $focus.Contains($store) -or !$focus.Contains('site:https://example.com/')){throw 'Wrong focused trial'}
[void]$record.Invoke($trialWeb,@(0,(New-Fixture @($gateway))))
if(Property $trialWeb 'Winner'){throw 'Unrelated Epic recovery selected a gateway rule'}
if($at.Invoke($trialWeb,@(1)).Item2.Sites -ne 'store.epicgames.com=1'){throw 'A single host blocked the search'}
[void]$record.Invoke($trialWeb,@(2,(New-Fixture @($store))))
[void]$record.Invoke($trialWeb,@(3,$after))
$merged=Property $trialWeb 'Winner'
if(!$canSave.Invoke($trialWeb,@($after)) -or $canSave.Invoke($trialWeb,@($two)) -or $canSave.Invoke($trialWeb,@($regression))){throw 'Bad final confirmation'}
try {
    [void]$pref.GetMethod('Write',$static).Invoke($null,@($demoPath,$merged))
    $again=$pref.GetMethod('Read',$static).Invoke($null,@($demoPath))
    if(!$merged.Equals($again)){throw 'Non-equivalent network profile after reload'}
    $cmd=$applyStock.Invoke($null,@($withVideo,$off,$false,$demoPath,$null))
    if(!$cmd.Contains('gateway.discord.gg') -or !$cmd.Contains('store.epicgames.com') -or $cmd.Contains('facebook.com')){throw 'Wrong combined rules'}
    foreach($bad in 'other.invalid=1','facebook.com=2','store.epicgames.com=77','gateway.discord.gg=1;gateway.discord.gg=3'){
        [IO.File]::WriteAllText($demoPath,('{"Sites":"'+$bad+'"}'))
        if($pref.GetMethod('Read',$static).Invoke($null,@($demoPath))){throw 'Unknown or duplicate host accepted'}
    }
} finally {[IO.File]::Delete($demoPath)}
$dnsFailure=New-Fixture @($store)
$row.GetProperty('Retryable',$instance).SetValue($dnsFailure.Results.Where({$_.Key -eq $store})[0].PSObject.BaseObject,$false)
if((Property (Plan $dnsFailure $off) 'Count') -ne 0){throw 'TLS tuning offered for DNS error'}
$req=[byte[]]::new(20)
$req[4]=33
$req[6]=164
$req[7]=66
$req[19]=123
$ack=[byte[]]::new(32)
[Array]::Copy($req,$ack,20)
$ack[0]=1
$ack[1]=1
$ack[3]=12
$ack[5]=18
$ack[21]=32
$ack[23]=8
$ack[25]=1
$req[5]=18
$valid=$targets.GetMethod('BindingResponse',$static)
if(!$valid.Invoke($null,@($req,$ack))){throw 'Rejected matching STUN response'}
$ack[19]=0
if($valid.Invoke($null,@($req,$ack))){throw 'Foreign STUN response accepted'}
$ack[19]=123
$ack[21]=0
if($valid.Invoke($null,@($req,$ack))){throw 'Missing mapped address accepted'}
$ack[21]=32
$ack[23]=20
if($valid.Invoke($null,@($req,$ack))){throw 'Truncated address accepted'}
# Loopback only. Drop the first datagram and send a foreign ID before a valid retransmission.
$listener=[Net.Sockets.UdpClient]::new([Net.IPEndPoint]::new([Net.IPAddress]::Loopback,0))
$deadline=[Threading.CancellationTokenSource]::new(5000)
try {
    $udpMethod=$targets.GetMethod('UdpAsync',$static)
    $uri=[uri]"stun://127.0.0.1:$($listener.Client.LocalEndPoint.Port)"
    $task=$udpMethod.Invoke($null,@($uri,$deadline.Token))
    if ($task.IsCompleted) {throw "STUN ended before the reply: $($task.Exception) $($task.Result)"}
    $first=$listener.ReceiveAsync($deadline.Token).AsTask().GetAwaiter().GetResult()
    $next=$listener.ReceiveAsync($deadline.Token).AsTask().GetAwaiter().GetResult()
    if(!$first.RemoteEndPoint.Equals($next.RemoteEndPoint) -or [Convert]::ToHexString($first.Buffer) -ne [Convert]::ToHexString($next.Buffer)){throw 'STUN retry changed transaction'}
    [Array]::Copy($next.Buffer,4,$ack,4,16)
    $ack[23]=8
    $ack[19]=$ack[19] -bxor 1
    [void]$listener.Send($ack,$ack.Length,$next.RemoteEndPoint)
    $ack[19]=$ack[19] -bxor 1
    [void]$listener.Send($ack,$ack.Length,$next.RemoteEndPoint)
    $reply=$task.GetAwaiter().GetResult()
    if(!$reply.Item1 -or $reply.Item2 -notmatch 'попытка 2'){throw 'STUN failed to recover packet loss'}
    $deadline.Cancel()
    $cancelled=$udpMethod.Invoke($null,@($uri,$deadline.Token))
    try { [void]$cancelled.GetAwaiter().GetResult(); throw 'Ignored STUN cancellation' }catch [OperationCanceledException] {}
}finally{$deadline.Dispose();$listener.Dispose()}
'Passed STUN retransmission after loss, transaction filtering, address validation and cancellation.'
$probeSource=(ServiceType 'SteamScan').GetMethod('ProbeSourceAsync',$static)
$quickScript=$probeSource.Invoke($null,@([enum]::Parse($mode,'All'),$quickKeys)).GetAwaiter().GetResult()
if($quickScript.Contains("@('S3Transfer'") -or !$quickScript.Contains("@('CommunityStyles'")){throw 'Quick Steam selection incorrect'}
"Passed host isolation, combined profiles, invalid host, DNS, STUN and scoped Steam script tests."
$archive='Assets/Fallback/zapret2-fallback.zip'
if(Test-Path $archive){
    $zip=[IO.Compression.ZipFile]::OpenRead((Resolve-Path $archive))
    $checked=0
    try {
        foreach($file in $zip.Entries.Where({$_.Name -like 'general*.bat'})){
            $reader=[IO.StreamReader]::new($file.Open())
            try{$bat=$reader.ReadToEnd() -replace '\^\s*\r?\n',' ' -replace '\s+',' '}finally{$reader.Dispose()}
            foreach($label in 'Off','Media','Cloud','All'){
                $argsText=$applyStock.Invoke($null,@($bat,[enum]::Parse($mode,$label),$false,$null,$merged))
                if($argsText.IndexOf('--name=ServiceTLS') -lt 0 -or
                    $argsText.IndexOf('--name=ServiceTLS') -gt $argsText.IndexOf('--name="Domain TLS"') -or
                    !$argsText.Contains('gateway.discord.gg') -or !$argsText.Contains('store.epicgames.com') -or
                    $argsText.Contains('SteamCommunityFastly') -ne ($label -in 'Media','All')){
                    throw "Failed profile composition $($file.Name) $label"
                }
                $checked++
            }
        }
        if(!$checked){throw 'No stock strategies found'}
        "Passed $checked offline stock strategy / mode combinations"
    } finally {$zip.Dispose()}
}
$working=New-Page $before $null 0
[void]$viewType.GetMethod('Begin',$instance).Invoke($working,@($true))
[void]$viewType.GetMethod('SetStatus',$instance).Invoke($working,@('Вариант 2 из 5'))
Save-View $working 'optimizing'
$pair=[Windows.Controls.StackPanel]::new()
$pair.Orientation='Horizontal'
$pair.Background=[Windows.Media.Brushes]::Black
$left=New-Page $before $null 0
$left.Width=360
$left.Margin=[Windows.Thickness]::new(0,0,10,0)
$done.Width=360
[void]$viewType.GetMethod("ShowUndo",$instance).Invoke($done,@($false))
[void]$pair.Children.Add($left)
[void]$pair.Children.Add($done)
Save-View $pair 'comparison' 680 730
"Passed trial plan, repeated confirmation, regression and isolated profile checks."
# The history file must round-trip missing probes but never restore a service command.
$entryType=ServiceType 'DiagnosticEntry'
$storeType=ServiceType 'DiagnosticHistory'
$capture=$entryType.GetMethod('Capture',$static)
$historyPath=Join-Path $dir ("fixture-"+[guid]::NewGuid().ToString('N')+'.json')
$store=$storeType.GetConstructors()[0].Invoke(@([string]$historyPath))
try{
    $records=[Array]::CreateInstance($entryType,21)
    for($i=0;$i -lt 21;$i++){
        $sample=if($i -eq 1){$incomplete}elseif($i -eq 0){$short}else{$before}
        $records[$i]=$capture.Invoke($null,@($sample,"general (ALT$i)",[TimeSpan]::FromSeconds(10+$i),$false,0))
    }
    [string[]]$keys=@($before.Results | Where-Object Ok | ForEach-Object { $_.Key })
    $records[2]=$capture.Invoke($null,@($after,'general (ALT4)',[TimeSpan]::FromSeconds(45),$true,2))
    $records[2].PassedBefore=$keys
    $records[3]=$capture.Invoke($null,@($before,'general (ALT4)',[TimeSpan]::FromSeconds(78),$true,0))
    $records[3].UnchangedReason='Ни один вариант не улучшил результат. Ниже показана исходная проверка.'
    $records[3].Trials=[string[]]@('Steam · вариант 1 · Отклонён · 1 из 3. Успех не повторился.','Steam · вариант 2 · Отклонён · 0 из 3. Стили сообщества · Время ожидания истекло.')
    $records[4]=$capture.Invoke($null,@($before,'general (ALT4)',[TimeSpan]::FromSeconds(23),$true,0))
    $records[5]=$capture.Invoke($null,@($unstableReport,'general (ALT4)',[TimeSpan]::FromSeconds(17),$false,0))
    $records[6]=$capture.Invoke($null,@($social,'general (ALT4)',[TimeSpan]::FromSeconds(17),$true,-2))
    $records[6].PassedBefore=$keys
    if(!$storeType.GetMethod('Save',$instance).Invoke($store,(,$records))){throw 'History save failed'}
    if([IO.File]::ReadAllText($historyPath) -match '"Context"|: *"fixture"|ImagePath'){throw 'History contains service context'}
    $loaded=$storeType.GetMethod('Load',$instance).Invoke($store,@())
    if(!$loaded[6].Passed -or $loaded[6].Score -ne '109 из 109' -or $loaded[6].Title -notlike '*+2*'){throw 'Optional probes in saved score'}
    $socialDiff=New-Page $social $null 2 $loaded[6].PassedBefore
    if($socialDiff.FindName('AfterScore').Text -notlike '*109/109*(+2)*' -or $socialDiff.FindName('Lost').Text -ne 'Ухудшений 0'){throw 'Optional probes in saved delta'}
    $restored=$entryType.GetMethod('ForViewing',$instance).Invoke($loaded[5],@())
    if($loaded[5].Subtitle -notlike '*Нестабильно 2*' -or @($restored.Results|Where-Object {Property $_ 'Unstable'}).Count -ne 2 -or
       (Property $restored 'CanRunTrials') -or $restored.Results.Where({$_.Key -eq 'S3Transfer'})[0].Detail -notmatch '2-я попытка'){throw 'Lost unstable history'}
    $showOutcome=$viewType.GetMethod('ShowOutcome',$instance)
    $priorRows=[Array]::CreateInstance($row,110)
    [Array]::Copy($after.Results,$priorRows,110)
    $priorScan=$report.GetConstructors()[0].Invoke(@($priorRows,'',$after.Time))
    $priorEntry=$capture.Invoke($null,@($priorScan,'general (ALT4)',[TimeSpan]::FromSeconds(10),$false,0))
    $oldPage=New-Page $priorScan 'Сохранённая проверка.' 0
    $showOutcome.Invoke($oldPage,@($priorEntry))
    if($oldPage.FindName('Headline').Text -notmatch '106 из 106' -or $oldPage.FindName('Trial').IsEnabled){throw 'Old catalog history lost or eligible for tuning'}
    $noChange=New-Page ($entryType.GetMethod('ForViewing',$instance).Invoke($loaded[3],@())) 'Сохранённая проверка. Для подбора запустите новую диагностику.' 0
    $showOutcome.Invoke($noChange,@($loaded[3]))
    if($noChange.FindName('Headline').Text -notmatch 'без изменений' -or $noChange.FindName('OutcomeReason').Text -ne $records[3].UnchangedReason -or $noChange.FindName('OutcomeReason').Visibility -ne 'Visible' -or $noChange.FindName('Comparison').Visibility -ne 'Collapsed'){throw 'Missing no-change result'}
    Save-View $noChange 'unchanged-history'
    $noChange.FindName('TrialLogButton').RaiseEvent([Windows.RoutedEventArgs]::new([Windows.Controls.Button]::ClickEvent))
    if($noChange.FindName('TrialItems').Items.Count -ne 2 -or $noChange.FindName('TrialItems').Visibility -ne 'Visible'){throw 'Trial history was lost'}
    Save-View $noChange 'trials-expanded'
    $showOutcome.Invoke($noChange,@($loaded[4]))
    if($noChange.FindName('OutcomeReason').Text -notmatch 'причина не сохранена'){throw 'Legacy outcome must not guess the cause'}
    [void]$display.Invoke($noChange,@($before,'general (ALT4)',$null,0,$null))
    if($noChange.FindName('OutcomeReason').Visibility -ne 'Collapsed'){throw 'Previous outcome leaked'}
    Save-View $noChange 'compact-retry'
    if($noChange.FindName('Action').ActualWidth -gt 175 -or $noChange.FindName('Action').ActualWidth -lt 110){throw 'Wrong retry button size'}
    [void]$display.Invoke($noChange,@($before,'general (ALT4)','Чтобы обновить результаты, нажмите «Проверить заново».',0,$null))
    $showOutcome.Invoke($noChange,@($loaded[3]))
    Save-View $noChange 'unchanged-result'
    Save-View $noChange 'unchanged-narrow' 680 360
    if($loaded[2].Title -notmatch '\+2' -or $loaded[3].Title -notmatch 'Без изменений'){throw 'Missing tuning status in history'}
    if($loaded.Count -ne 20 -or $loaded[0].Strategy -ne 'general (ALT0)' -or !$loaded[0].Quick){throw 'Invalid saved history'}
    $restored=$entryType.GetMethod('ForViewing',$instance).Invoke($loaded[1],@())
    if($restored.Context -or $report.GetProperty('Complete',$instance).GetValue($restored)){throw 'Invalid live context or incomplete flags'}
    $v=New-Page $short $null 0
    $viewType.GetMethod('SetHistory',$instance).Invoke($v,(,$loaded))
    # Switching tabs must select an existing snapshot without emitting Run.
    $script:launches=[Collections.Generic.List[bool]]::new()
    $script:selection=$null
    $onRun=[Action[bool]]{ param($tune) $script:launches.Add($tune) }
    $onSelect=[Action[object]]{ param($entry) $script:selection=$entry }
    $viewType.GetEvent('Run',$instance).GetAddMethod($true).Invoke($v,@($onRun))
    $viewType.GetEvent('Selected',$instance).GetAddMethod($true).Invoke($v,@($onSelect))
    function Click-CheckButton($page,$key) {
        $page.FindName($key).RaiseEvent([Windows.RoutedEventArgs]::new([Windows.Controls.Button]::ClickEvent))
    }
    Click-CheckButton $v 'FullTab'
    if(![object]::ReferenceEquals($script:selection,$loaded[1])){throw 'Wrong full history selection'}
    Click-CheckButton $v 'QuickTab'
    if(![object]::ReferenceEquals($script:selection,$loaded[0]) -or $script:launches.Count){throw 'Switching tabs started a check'}
    $onlyQuick=[Array]::CreateInstance($entryType,1)
    $onlyQuick[0]=$loaded[0]
    $viewType.GetMethod('SetHistory',$instance).Invoke($v,(,$onlyQuick))
    Click-CheckButton $v 'FullTab'
    if($null -ne $script:selection -or $script:launches.Count){throw 'An untested mode must remain idle'}
    Click-CheckButton $v 'QuickTab'
    $viewType.GetMethod('SetHistory',$instance).Invoke($v,(,$loaded))
    Click-CheckButton $v 'Action'
    if($script:launches.Count -ne 1 -or $script:launches[0]){throw 'Repeat did not trigger a normal check'}
    $viewType.GetEvent('Run',$instance).GetAddMethod($true).Invoke($samplePage,@($onRun))
    Click-CheckButton $samplePage 'Action'
    Click-CheckButton $samplePage 'Trial'
    if($script:launches.Count -ne 3 -or $script:launches[1] -or !$script:launches[2]){throw 'Repeat and Cloud actions mixed'}
    $updateTg=$viewType.GetMethod('UpdateTg',$instance)
    $script:tgStarts=0
    $onTg=[Action]{ $script:tgStarts++ }
    $viewType.GetEvent('EnableTgRequested',$instance).GetAddMethod($true).Invoke($samplePage,@($onTg))
    $updateTg.Invoke($samplePage,@($false,$false))
    $tgButton=$samplePage.FindName('EnableTg')
    if($tgButton.Visibility -ne 'Visible' -or !$tgButton.IsEnabled){throw 'Missing TGWS action'}
    Click-CheckButton $samplePage 'EnableTg'
    Save-View $samplePage 'cloud-buttons'
    Save-View $samplePage 'cloud-narrow' 680 360
    $updateTg.Invoke($samplePage,@($false,$true))
    Click-CheckButton $samplePage 'EnableTg'
    if($tgButton.IsEnabled -or $samplePage.FindName('Trial').IsEnabled){throw 'Concurrent TGWS actions'}
    $updateTg.Invoke($samplePage,@($true,$false))
    Click-CheckButton $samplePage 'EnableTg'
    if($tgButton.Visibility -ne 'Collapsed' -or $script:tgStarts -ne 1){throw 'TGWS duplicate start'}
    $done=New-Page $after 'Правила сохранены для этой сети и стратегии. Steam · медиа.' 2 $loaded[2].PassedBefore
    $showOutcome.Invoke($done,@($loaded[2]))
    if($done.FindName('Headline').Text -ne 'Настройки применены' -or $done.FindName('OutcomeReason').Visibility -ne 'Collapsed'){throw 'Applied result missing'}
    $viewType.GetMethod('ShowUndo',$instance).Invoke($done,@($true))
    $updateTg.Invoke($done,@($false,$false))
    function Assert-Color($view,$key,$brush){
        if($view.FindName($key).Foreground -ne $view.FindResource($brush)){throw "Wrong color for $key ($brush)"}
    }
    if($done.FindName('Comparison').Visibility -ne 'Visible' -or $done.FindName('AfterScore').Text -notmatch '\(\+2\)' -or $done.FindName('SteamRows').Children[0].ToolTip -notmatch 'Улучшений 2'){throw 'Incorrect saved diff'}
    Assert-Color $done BeforeScore BrushDanger
    Assert-Color $done AfterScore BrushSuccess
    Save-View $done 'strategy-diff'
    $done.FindName('SteamRows').Children[0].RaiseEvent([Windows.RoutedEventArgs]::new([Windows.Controls.Button]::ClickEvent))
    Save-View $done 'strategy-detail'
    $worse=New-Page $before $null 0 ([string[]]$after.Results.Key)
    Assert-Color $worse BeforeScore BrushSuccess
    Assert-Color $worse AfterScore BrushDanger
    if($worse.FindName('SteamRows').Children[0].ToolTip -notmatch 'Ухудшений 2'){throw 'Regression missing from diff'}
    Save-View $worse 'strategy-worse'
    $mixed=New-Page (New-Fixture @('CommunityScript')) $null 0 ([string[]]($after.Results.Key | Where-Object {$_ -ne 'CommunityStyles'}))
    Assert-Color $mixed AfterScore BrushTextPrimary
    if($mixed.FindName('SteamRows').Children[0].ToolTip -notmatch 'Улучшений 1 · Ухудшений 1'){throw 'Mixed changes merged'}
    Save-View $mixed 'strategy-mixed' 680 360
    $probeCtor=(ServiceType 'ProbeUpdate').GetConstructors()[0]
    $updateProbe=$viewType.GetMethod('UpdateProbe',$instance)
    function Send-Probe($view,$item,[int]$phase=0,[switch]$start){
        $arguments=[object[]]@($item.Key,$null)
        if(!$start){$arguments[1]=$item.PSObject.BaseObject}
        $eventData=$probeCtor.Invoke($arguments)
        $updateProbe.Invoke($view,@($eventData,$phase))
    }
    $beginFull=$viewType.GetMethod('BeginFullCheck',$instance)
    foreach($phase in 1,2,3){
        $beginFull.Invoke($working,@(($phase -gt 1),$phase))
        Send-Probe $working $after.Results[39] ($phase-1)
        if($working.FindName('Progress').Value -ne 0 -or $working.FindName('SteamCount').Text -ne 'Проверено 0/40'){throw 'Previous phase leaked'}
        foreach($item in $after.Results[0..37]){Send-Probe $working $item $phase}
        if($working.FindName('Progress').Value -ne 38 -or $working.FindName('Progress').Maximum -ne $after.Results.Length){throw 'Wrong full test progress'}
    }
    $live=New-Page $after $null 0
    $viewType.GetMethod('Begin',$instance).Invoke($live,@($false))
    if($live.FindName('ResultsPanel').Visibility -ne 'Visible' -or $live.FindName('SteamCount').Text -ne 'Проверено 0/40' -or $live.FindName('SiteCount').Text -ne 'Проверено 0/69' -or $live.FindName('OptionalCount').Text -ne 'Проверено 0/4'){throw 'Initial groups missing'}
    Save-View $live 'live-start'
    foreach($item in $before.Results[0..23]+$before.Results[32..51]){Send-Probe $live $item}
    foreach($item in $before.Results[24..27]+$before.Results[52..57]){Send-Probe $live $item -start}
    Send-Probe $live $before.Results[0] -start
    Send-Probe $live $before.Results[0]
    if($live.FindName('Progress').Value -ne 44 -or $live.FindName('CurrentProbe').Text -notmatch 'Ещё в работе 9'){throw 'Repeat or late start counted twice'}
    Save-View $live 'live-full'
    Save-View $live 'live-narrow' 680 360
    foreach($item in $before.Results){Send-Probe $live $item}
    if($live.FindName('Progress').Value -ne 113 -or $live.FindName('SteamCount').Text -ne 'Проверено 40/40' -or $live.FindName('OptionalCount').Text -ne 'Проверено 4/4' -or $live.FindName('Summary').Text -notlike '*107/109'){throw 'Completed and successful probes confused'}
    'Passed full live lists, retry deduplication and consecutive optimization phases.'
    if(!$mini.FindName('Trial').IsEnabled -or (New-Page (New-Fixture $tgKeys) $null 0).FindName('Trial').IsEnabled){throw 'Wrong quick or Telegram-only tuning state'}
    'Passed manual diagnostics, saved tabs, empty mode, TGWS, optimization progress and persisted diff.'
    $viewType.GetMethod('ShowHistory',$instance).Invoke($v,@($true))
    Save-View $v 'history'
    Save-View $v 'history-small' 620 360
    $viewType.GetMethod('ShowHistory',$instance).Invoke($v,@($false))
    $viewType.GetMethod('Begin',$instance).Invoke($v,@($false))
    if($v.FindName('Progress').Maximum -ne 24 -or $v.FindName('SteamCount').Text -ne 'Проверено 0/10'){throw 'Wrong quick totals'}
    $v.FindName('SteamRows').Children[0].RaiseEvent([Windows.RoutedEventArgs]::new([Windows.Controls.Button]::ClickEvent))
    Send-Probe $v $short.Results[0] -start
    if($v.FindName('SteamRows').Children[1].Children[0].Text -notlike '*Проверяем*'){throw 'Live details missing'}
    $retryEvent=$probeCtor.Invoke(@($short.Results[0].Key,$null))
    (ServiceType 'ProbeUpdate').GetProperty('Rechecking',$instance).SetValue($retryEvent,$true)
    $updateProbe.Invoke($v,@($retryEvent,0))
    if($v.FindName('Progress').Value -ne 0 -or $v.FindName('CurrentProbe').Text -notlike 'Перепроверяем*' -or
       $v.FindName('SteamRows').Children[1].Children[0].Text -notlike '*Перепроверяем*'){throw 'Retry not visible or double counted'}
    foreach($item in $short.Results[0..7]){Send-Probe $v $item}
    if($v.FindName('SteamRows').Children[1].Children[0].Text -notlike '*Успешно*'){throw 'Live result missing'}
    Send-Probe $v $short.Results[8] -start
    if($v.FindName('Timing').Text -notmatch 'Прошло.*Осталось.*≈' -or $v.FindName('HistoryButton').IsEnabled){throw 'Missing timer or history enabled during scan'}
    Save-View $v 'running'
    [void]$display.Invoke($v,@($short,'general (ALT0)',$null,0,$null))
    Send-Probe $v $short.Results[8]
    if($v.FindName('CurrentProbe').Visibility -eq 'Visible' -or $v.FindName('SteamCount').Text -like 'Проверено*'){throw 'Late progress leaked into saved report'}
    if(!$v.FindName('HistoryButton').IsEnabled -or $v.FindName('Timing').Visibility -eq 'Visible'){throw 'Clock did not stop'}
    [IO.File]::WriteAllText($historyPath,'[]')
    if($storeType.GetMethod('Load',$instance).Invoke($store,@()).Length){throw 'Empty history'}
    'Passed diagnostics history, file limit, read-only snapshot, timer and navigation checks.'
}finally{[IO.File]::Delete($historyPath)}
