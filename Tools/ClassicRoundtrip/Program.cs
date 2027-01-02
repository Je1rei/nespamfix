// Guest-only acceptance with actual Classic implementation and real Rust client.
// The test overrides only the Classic profile resolver and the release source.
using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Security.Cryptography;
using System.Security.Principal;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;

string work=Path.TrimEndingDirectorySeparator(AppContext.BaseDirectory);
if(Environment.MachineName!="DESKTOP-BEKIN16" ||
   !System.Text.RegularExpressions.Regex.IsMatch(work,@"^C:\\Program Files\\RustBridgeQA-[0-9a-f]{16}$") ||
   (args.Length!=1 && args is not ["--classic","--after-rust",_]) || !new WindowsPrincipal(WindowsIdentity.GetCurrent()).IsInRole(WindowsBuiltInRole.Administrator))
    throw new Exception("Isolated guest only");
var a=args[0] is "upgrade403" or "upgrade404" ? Assembly.Load(File.ReadAllBytes(Path.Combine(work,"Nespamfix.dll"))) : Assembly.LoadFrom(Path.Combine(work,"Nespamfix.dll"));
Type T(string name)=>a.GetType("NetFix.Services."+name,true)!;
const BindingFlags flags=BindingFlags.Instance|BindingFlags.Static|BindingFlags.Public|BindingFlags.NonPublic;
object New(string name,params object?[] values)=>Activator.CreateInstance(T(name),flags,null,values,null)!;
object? Call(object x,string name,params object?[] values){
    try{return (x as Type??x.GetType()).GetMethod(name,flags)!.Invoke(x is Type?null:x,values);}
    catch(TargetInvocationException ex){throw ex.InnerException!;}
}
string host=Environment.ProcessPath!;
var sid=WindowsIdentity.GetCurrent().User!.Value;
string key=Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(sid+"|"+host.ToUpperInvariant())))[..32];
string root=Path.Combine(@"C:\Program Files\Nespamfix Editions",key);
var fixture=Path.Combine(work,"fixture");
string Resolve(string s){
    if(s.Contains("..") || s.Contains(':')||Path.IsPathRooted(s))throw new Exception("Invalid fixture key");
    return Path.Combine(fixture,s);
}
if(args[0] is "upgrade403" or "upgrade404"){
    var (previous,targetVersion)=args[0]=="upgrade404"?("1.2.1.404","1.2.1.405"):("1.2.1.403","1.2.1.404");
    // Run in a separate guest session. Hold the instance mutex so neither GUI
    // can adopt the user's profile while we exercise the original update worker.
    if(Process.GetCurrentProcess().SessionId!=0)throw new Exception("SSH session only");
    using var mutex=new Mutex(true,"Nespamfix_SingleInstance_Mutex",out bool created);
    if(!created)throw new Exception("Occupied session");

    var done=Task.Run(async ()=>{
        var (offer,download)=await ReleaseFixture.Accept(T("UpdateService"),targetVersion,work,Test);
        var stage=(Task<string>)Call(T("UpdateInstaller"),"StageAsync",download,CancellationToken.None)!;
        string folder=await stage;
        Log("STAGED "+folder);
        string exe=Path.Combine(work,"Nespamfix.exe");
        Test(FileVersionInfo.GetVersionInfo(exe).FileVersion==previous,"original "+previous+" host");
        using var parent=Process.Start(new ProcessStartInfo(exe){UseShellExecute=false,WorkingDirectory=work,ArgumentList={"--restarted","--autostart"}})!;
        using var worker=Process.Start(new ProcessStartInfo(Path.Combine(folder,"Nespamfix.exe")){
            WorkingDirectory=folder,UseShellExecute=false,ArgumentList={"--apply-verified-update",parent.Id.ToString(),parent.StartTime.ToUniversalTime().Ticks.ToString(),exe}})!;
        try{
            for(int i=0;i<120&&!File.Exists(Path.Combine(folder,"ready"))&&!worker.HasExited;i++)await Task.Delay(50);
            Test(File.Exists(Path.Combine(folder,"ready")),"previous worker ready");
        }finally{if(!parent.HasExited)parent.Kill();parent.WaitForExit();}
        Test(worker.WaitForExit(35000)&&worker.ExitCode==0,"worker completed "+(worker.HasExited?worker.ExitCode:-1));
        using var archive=System.IO.Compression.ZipFile.OpenRead(Path.Combine(work,$"Nespamfix-{targetVersion}-win-x64.zip"));
        foreach(var entry in archive.Entries.Where(x=>x.Name.Length!=0)){
            using var stream=entry.Open();
            string target=Path.Combine(work,entry.FullName.Split('/',2)[1]);
            if(!SHA256.HashData(stream).SequenceEqual(SHA256.HashData(File.ReadAllBytes(target))))throw new InvalidDataException(entry.FullName);
        }
        Test(FileVersionInfo.GetVersionInfo(exe).FileVersion==targetVersion,"all installed files match "+targetVersion+" ZIP");
        foreach(var proc in Process.GetProcessesByName("Nespamfix").Where(p=>p.SessionId==0 && p.MainModule?.FileName==exe))
            Test(proc.WaitForExit(16000),"secondary client exited");
        Call(T("UpdateInstaller"),"DeleteWork",folder);
    });
    try{done.GetAwaiter().GetResult();Log($"PASS {previous} to {targetVersion}");}
    catch(Exception e){Log("FAIL "+e);Environment.ExitCode=1;}
    return;
}
var owner=New("EditionProfile",(Func<string,string>)Resolve);
var bridge=New("EditionBridge",root,host,owner);
string path=Path.Combine(root,"active.json");
string Current()=>Path.Combine(root,JsonNode.Parse(File.ReadAllBytes(path))!["Id"]!.GetValue<string>(),"profile");
void Write(string k,byte[] b){var f=Resolve(k);Directory.CreateDirectory(Path.GetDirectoryName(f)!);File.WriteAllBytes(f,b);}
void Save(string k,object data)=>Write(k,JsonSerializer.SerializeToUtf8Bytes(data));
byte[] Read(string k)=>File.ReadAllBytes(Resolve(k));
void Log(string s)=>File.AppendAllText(Path.Combine(work,"progress.txt"),s+Environment.NewLine);
void Test(bool b,string s){if(!b)throw new Exception(s);Log("PASS "+s);}
const string settings="appdata/settings.json",vpn="appdata/Vpn/profiles.dpapi";
const string v1="vless://00000000-0000-4000-8000-000000000001@127.0.0.1:20001?type=tcp#Local%201";
const string v2="vless://00000000-0000-4000-8000-000000000002@127.0.0.1:20002?type=ws&path=%2Fa#Local%202";
string[] names()=>Directory.GetFiles(fixture,"*",SearchOption.AllDirectories).Select(s=>Path.GetRelativePath(fixture,s).Replace('\\','/')).ToArray();
string Hash()=>Convert.ToHexString(SHA256.HashData(names().Order().SelectMany(k=>SHA256.HashData(Read(k))).ToArray()));
JsonNode Plain(string path)=>JsonNode.Parse(ProtectedData.Unprotect(File.ReadAllBytes(path),null,DataProtectionScope.CurrentUser))!;
async Task Switch(bool upgrade=false){
    string version=args[0]=="older"?"1.2.1.405rust":"1.2.1.407rust";
    var (offer,package)=await ReleaseFixture.Accept(T("UpdateService"),version,work,Test);
    try{
        await (Task)(upgrade?Call(bridge,"UpdateRustAsync",offer,package,CancellationToken.None):Call(bridge,"ActivateAsync",offer,package,names(),new[]{"zapret"},CancellationToken.None))!;
    }finally{
        var verified=(string)package.GetType().GetProperty("Path")!.GetValue(package)!;
        File.Delete(verified);
    }
}
try{
    var step=args[0];
    Log("START "+step);
    if(step=="diagnose-import"){
        string? ReportLine() => T("EditionBridge").GetProperty("LastImportFailure",flags)!.GetValue(null) as string;
        const string strategy="appdata/zapret_configs_v2.json";
        var old=Read(strategy);
        var before=Hash();
        try {
            Save(strategy,new {CurrentConfig="missing-test-only.bat"});
            bool refused=false;
            try { await Switch(); }
            catch(InvalidDataException e) when(e.Message.Contains("нет выбранной стратегии Zapret",StringComparison.Ordinal)){refused=true;}
            Test(refused&&!File.Exists(path),"unknown strategy reported, Classic remains active");
            Test(ReportLine()?.EndsWith("STRATEGY_UNKNOWN",StringComparison.Ordinal)==true,
                 "support report retains the refusal stage");
        } finally { Write(strategy,old); }
        Test(before==Hash(),"failed migration preserved Classic");
        string Message(string line)=>(string)Call(T("EditionBridge"),"ImportFailure",line,"test")!;
        Test(!Message("FAILED foreign VPN_PROFILE").Contains("правила VPN") &&
             !Message("FAILED test secret-placeholder").Contains("secret-placeholder") &&
             ReportLine()?.EndsWith("INVALID_REPLY",StringComparison.Ordinal)==true,
             "untrusted diagnostic payload ignored");
    }
    else if(step=="classic-login-checks"){
        AutostartChecks.Run(work,T("ClassicAutostart"),Test);
    }
    else if(step=="--autostart"){
        Environment.SetEnvironmentVariable("NESPAMFIX_MANUAL_SPEED","1");
        if(!File.Exists(path))throw new Exception("No test edition");
        Test(Call(T("EditionStartup"),"OpenClassic",bridge,args,false) is false,"Classic forwarded automatic startup");
    }
    else if(step=="login-profile"){
        var c=JsonNode.Parse(Read(settings))!;
        foreach(var field in new[]{"autostartApp","autostartZapret","autostartTgWsProxy","startMinimizedToTray","tgWsProxySilentStart","enableZapret","enableTgWsProxy"})c[field]=true;
        c["tgWsProxyCheckUpdates"]=false;
        Save(settings,c);
        File.WriteAllText(Path.Combine(work,"initial.sha"),Hash());
    }
    else if(step=="check-login"){
        var c=JsonNode.Parse(File.ReadAllBytes(Path.Combine(Current(),"settings.json")))!;
        Test(new[]{"classicStartup","startHidden","startZapret","startTelegram","noTelegramWindow"}.All(k=>c[k]!.GetValue<bool>()) && c["startVpn"]!.GetValue<bool>()==false,"login preferences and VPN opt out");
    }
    else if(step=="login-return"){
        await (Task)Call(bridge,"ReturnAsync",CancellationToken.None)!;
        var c=JsonNode.Parse(Read(settings))!;
        Test(!File.Exists(path)&&new[]{"autostartApp","autostartZapret","autostartTgWsProxy","startMinimizedToTray","tgWsProxySilentStart"}.All(k=>c[k]!.GetValue<bool>()) && !c["autostartVpn"]!.GetValue<bool>(),"return preserved login settings");
    }
    else if(step=="--classic"){
        Test(RecoveryDialog.Answer(()=> (bool)Call(T("EditionStartup"),"OpenClassic",bridge,args,false)!,true,"Nespamfix"),"confirmed real return dialog");
        Test(!File.Exists(path),"UI requested return committed");
    }
    else if(step=="init"){
        Call(T("EditionStartup"),"VerifyOwner");
        if(Directory.Exists(root)||Directory.Exists(fixture))throw new Exception("Existing case");
        Save(settings,new {theme="Dark",uiSoundsVolume=0.27,uiSoundsEnabled=false,mode=1,enableVpn=true,autoUpdates=false,discordRpcEnabled=false,
            autostartVpn=false,autoRepair=false,rememberWindowSize=false,zapretGeneration=2,unknownClassic="preserve",mouseTrail=true,
            postStartActions=new[]{new {kind=0,title="Site",target="https://example.invalid/"}},customDnsServers=Array.Empty<object>()});
        Write("appdata/.onboarded",[49]);
        Save("appdata/zapret_configs_v2.json",new{CurrentConfig="general.bat",FavoriteConfigs=new[]{"general.bat"}});
        Save("appdata/levels/example.json",new{title="QA"});
        Save("tgwsproxy/config.json",new {secret=new string('a',32),host="127.0.0.1",port=19833,no_secure=true,customKey="keep"});
        Write("zapret/v2/lists/list-general-user.txt","example.invalid\r\n"u8.ToArray());
        Save("mods/lists/QA/mod.json",new{type="list",name="QA"});
        Write("mods/lists/QA/list.txt","example.invalid\r\n"u8.ToArray());
        var dp=new{ActiveServer=v2,Subscriptions=new[]{new{Source="https://one.invalid/sample",Title="One",Servers=new[]{v1},Direct=new[]{"one.invalid"},Proxy=Array.Empty<string>(),Block=Array.Empty<string>(),Future=17},new{Source="https://two.invalid/sample",Title="Two",Servers=new[]{v2},Direct=Array.Empty<string>(),Proxy=Array.Empty<string>(),Block=Array.Empty<string>(),Future=18}},
            Applications=new[]{"example.exe"},ApplicationFiles=new Dictionary<string,string>{{"example.exe",@"C:\QA\example.exe"}},AppMode=1,OtherSelection=new{Applications=new[]{"direct.exe"},Files=new Dictionary<string,string>{{"direct.exe",@"C:\QA\direct.exe"}},Previews=new{}},
            Direct=new[]{"site.invalid"},Proxy=new[]{"proxy.invalid"},Block=new[]{"block.invalid"},KillSwitchEnabled=true,SniffDomains=false,TunnelMtu=1280,DnsProvider=1,AutoUpdateSubscriptions=false,UseSubscriptionRules=true,SubscriptionUpdateHours=12,FutureFlag=true};
        Write(vpn,ProtectedData.Protect(JsonSerializer.SerializeToUtf8Bytes(dp),null,DataProtectionScope.CurrentUser));
        File.WriteAllText(Path.Combine(work,"initial.sha"),Hash());
        File.WriteAllText(Path.Combine(work,"owner.key"),key);
    }
    else if(step is "import" or "older" or "update"){await Switch(step=="update");}
    else if(step=="run"||step=="forward"||step=="startup"||step=="panel"){
        await (Task)Call(bridge,"LaunchAsync",step=="startup"?"--startup":step=="panel"?"--vpn":null,CancellationToken.None)!;
    }
    else if(step=="check"||step=="change"){
        string p=Current();
        var c=JsonNode.Parse(File.ReadAllBytes(Path.Combine(p,"settings.json")))!;
        var q=c["routing"]!;
        var acc=Plain(Path.Combine(p,"servers.dat"));
        Test(acc["source"]!.ToString()=="https://two.invalid/sample"&&acc["others"]!.AsArray().Count==1&&acc["sub"]!["profiles"]![0]!["port"]!.ToString()=="20002","two subscriptions and active server");
        Test(q["applications"]![0]!.ToString()=="example.exe"&&q["alternateApplications"]![0]!.ToString()=="direct.exe"&&q["protectedPaths"]![0]!.ToString()==@"C:\QA\example.exe"&&q["mode"]!.ToString()=="OnlySelected"&&q["killSwitch"]!.GetValue<bool>(),"selected route, alternate list, executable and guard");
        Test(q["googleDns"]!.GetValue<bool>()&&q["lowMtu"]!.GetValue<bool>()&&!q["sniffDomains"]!.GetValue<bool>()&&q["proxy"]![0]!.ToString()=="proxy.invalid","DNS, MTU, sniffing and rules");
        Test(c["soundVolume"]!.ToString()=="27"&&c["mouseTrail"]!.GetValue<bool>()&&c["buttonScenario"]!["start"]![0]!["Site"]!=null&&c["tgPort"]!.ToString()=="19833","preferences, scenario, Telegram");
        Test(Directory.EnumerateFiles(p,"list.txt",SearchOption.AllDirectories).Any()&&c["legacyTracksId"]!=null,"mods and tracks");
        if(step=="change"){
            c["soundVolume"]=64;c["light"]=true;q["googleDns"]=false;
            c["glassBackground"]="wallpaper";c["glassDensity"]="dense";
            c["startHidden"]=false;
            File.WriteAllBytes(Path.Combine(p,"settings.json"),JsonSerializer.SerializeToUtf8Bytes(c));
        }
    }
    else if(step=="missing"||step=="conflict"){
        string changed=step=="missing"?Path.Combine(Current(),"servers.dat"):Resolve(settings);
        var original=File.ReadAllBytes(changed);
        if(step=="missing")File.Delete(changed);else File.AppendAllText(changed," ");
        var before=Hash();
        try{
            bool refused=false;
            try{await (Task)Call(bridge,"ReturnAsync",CancellationToken.None)!;}
            catch(Exception e) when (e is IOException or InvalidOperationException or InvalidDataException){refused=true;}
            Test(refused&&File.Exists(path)&&before==Hash(),"safe refusal: "+step);
        }finally{File.WriteAllBytes(changed,original);}
    }
    else if(step is "absent" or "damaged"){
        string p=Current(),previous=Hash();
        var folder=Directory.GetParent(p)!.FullName;
        var client=Path.Combine(folder,"client","NespamfixRust.exe");
        var old=File.ReadAllBytes(path);
        string saved=Path.Combine(folder,"original.exe");
        File.Move(client,saved);
        if(step=="damaged") File.WriteAllBytes(client,"broken"u8.ToArray());
        var profileFile=Path.Combine(p,"servers.dat");
        var encrypted=File.ReadAllBytes(profileFile);
        bool Recover()=> (bool)Call(T("EditionStartup"),"OpenClassic",bridge,Array.Empty<string>(),false)!;
        foreach(bool accept in new[]{false,true}){
            bool opened=RecoveryDialog.Answer(Recover,accept,"Восстановление Nespamfix");
            Test(opened==accept && (accept ? !File.Exists(path)&&File.Exists(Path.Combine(folder,"recovery.json")) : old.SequenceEqual(File.ReadAllBytes(path))) &&
                Hash()==previous && encrypted.SequenceEqual(File.ReadAllBytes(profileFile)),step+" recovery accept="+accept+" both profiles retained");
        }
    }
    else if(step=="again"){
        var c=JsonNode.Parse(File.ReadAllBytes(Path.Combine(Current(),"settings.json")))!;
        Test(c["soundVolume"]!.ToString()=="64"&&c["light"]!.GetValue<bool>()&&!c["routing"]!["googleDns"]!.GetValue<bool>()&&c["glassDensity"]!.ToString()=="dense"&&c["glassBackground"]!.ToString()=="wallpaper","repeat import including Liquid Glass and VPN edits");
    }
    else if(step=="return-unedited"){
        var before=Hash();
        await (Task)Call(bridge,"ReturnAsync",CancellationToken.None)!;
        Test(!File.Exists(path)&&before==Hash(),"roundtrip preserved custom fixture");
    }
    else if(step=="back"||step=="unchanged"){
        await (Task)Call(bridge,"ReturnAsync",CancellationToken.None)!;
        Test(!File.Exists(path),"Classic marker restored");
        if(step=="unchanged")Test(Hash()==File.ReadAllText(Path.Combine(work,"initial.sha")),"byte-identical unmodified Classic files");
        else{
            var c=JsonNode.Parse(Read(settings))!;var v=Plain(Resolve(vpn));
            Test(c["uiSoundsVolume"]!.GetValue<double>()==0.64&&c["unknownClassic"]!.ToString()=="preserve"&&c["theme"]!.ToString()=="Light","return settings and preserve unknown field");
            Test(c["rustGlassDensity"]!.ToString()=="dense"&&c["rustGlassBackground"]!.ToString()=="wallpaper","Classic carries Liquid Glass options");
            Test(v["DnsProvider"]!.ToString()=="0"&&v["FutureFlag"]!.GetValue<bool>()&&v["ActiveServer"]!.ToString()==v2&&v["Subscriptions"]![1]!["Future"]!.ToString()=="18"&&v["OtherSelection"]!["Files"]!["direct.exe"]!.ToString()==@"C:\QA\direct.exe","return encrypted VPN, exact links, alternate paths and unknown fields");
        }
    }
    else throw new Exception("Invalid case");
    Log("DONE "+step);
}catch(Exception ex){Log("FAIL "+ex.GetType().Name+" "+ex.Message+" "+ex.StackTrace?.Split('\n').FirstOrDefault());Environment.ExitCode=1;}
