// Load the exact built Classic DLL, inject only disposable profile locations,
// and exercise its real IPC using a Rust process with synthetic subscriptions.
using System.IO;
using System.IO.Compression;
using System.Reflection;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;

if (args.Length != 2) throw new ArgumentException("Expected Classic DLL and compiled Rust test peer");
var assembly = Assembly.LoadFrom(Path.GetFullPath(args[0]));
Type Service(string name) => assembly.GetType("NetFix.Services." + name, throwOnError: true)!;
const BindingFlags all = BindingFlags.Instance | BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public;
object New(string service, params object?[] values) =>
    Activator.CreateInstance(Service(service), all, null, values, null)!;
object? Call(object target, string name, params object?[] values)
{
    Type t = target as Type ?? target.GetType();
    try { return t.GetMethod(name, all)!.Invoke(target is Type ? null : target, values); }
    catch (TargetInvocationException e) { throw e.InnerException!; }
}
if (args[1].EndsWith(".zip", StringComparison.OrdinalIgnoreCase))
{
    // Exercise the real 403 stager with no live installation and never run its installer.
    if (Environment.MachineName != "DESKTOP-BEKIN16" ||
        !AppContext.BaseDirectory.StartsWith(Path.GetTempPath(), StringComparison.OrdinalIgnoreCase) ||
        assembly.GetName().Version != new Version(1,2,1,403)) throw new InvalidOperationException("Not a 403 VM staging test");
    string archive = Path.GetFullPath(args[1]);
    var stager = Service("UpdateInstaller");
    var verified = New("UpdateService+VerifiedDownload",archive,SHA256.HashData(File.ReadAllBytes(archive)));
    var work = await (Task<string>)Call(stager,"StageAsync",verified,CancellationToken.None)!;
    try
    {
        var product = System.Diagnostics.FileVersionInfo.GetVersionInfo(Path.Combine(work,"incoming","Nespamfix.exe"));
        Check(product.FileVersion=="1.2.1.404","original 403 installer stages Classic 404");
    }
    finally { Call(stager,"DeleteWork",work); }
    Check(!Directory.Exists(work),"staging files cleaned up");
    return;
}
var root = Directory.CreateTempSubdirectory("EditionChecks-").FullName;
string editions = Path.Combine(root, "editions");
string marker = Path.Combine(editions, "active.json");
string classic = Path.Combine(root, "Классическая версия");
string? Resolve(string name) => name.StartsWith("appdata/", StringComparison.Ordinal) || name.StartsWith("mods/", StringComparison.Ordinal)
    ? Path.Combine(classic, name) : null;
string PathFor(string name) => Resolve(name)!;
var profile = New("EditionProfile", (Func<string, string?>)Resolve);
var bridge = New("EditionBridge", editions, Path.Combine(root, "Nespamfix.exe"), profile);
var peer = File.ReadAllBytes(args[1]);
const string settings = "appdata/settings.json";
const string vpn = "appdata/Vpn/profiles.dpapi";
const string mod = "mods/lists/тест/домены.txt";
string[] names = [settings, vpn, mod];
foreach (var key in names) Directory.CreateDirectory(Path.GetDirectoryName(PathFor(key))!);
byte[] Protect(byte[] bytes) => ProtectedData.Protect(bytes, null, DataProtectionScope.CurrentUser);
byte[] Plain(string key) => ProtectedData.Unprotect(File.ReadAllBytes(PathFor(key)), null, DataProtectionScope.CurrentUser);
var original = JsonSerializer.SerializeToUtf8Bytes(new {userValue="пример", uiSoundsVolume=0.1, enableVpn=true});
var initialVpn = Protect(JsonSerializer.SerializeToUtf8Bytes(new
{
    ActiveServer="test-server-a", Subscriptions=new[]{new { Source="https://subscription.invalid/sample", Servers=new[]{"test-server-a","test-server-b"},Direct=Array.Empty<string>(),Proxy=Array.Empty<string>(),Block=Array.Empty<string>() }},
    AppMode=1, Applications=new[]{"Codex.exe","Python.exe"}, KillSwitchEnabled=true,
    Direct=Array.Empty<string>(), Proxy=Array.Empty<string>(), Block=Array.Empty<string>()
}));
void Seed()
{
    File.WriteAllBytes(PathFor(settings), original);
    File.WriteAllBytes(PathFor(vpn), initialVpn);
    File.WriteAllText(PathFor(mod), "example.invalid");
}
void Fault(string fault) => File.WriteAllText(Path.Combine(root,"fault"),fault);
bool Same() => original.SequenceEqual(File.ReadAllBytes(PathFor(settings))) && initialVpn.SequenceEqual(File.ReadAllBytes(PathFor(vpn)));
void Check(bool ok, string label)
{
    if (!ok) throw new Exception(label);
    Console.WriteLine("PASS " + label);
}
async Task Reject(Func<Task> action, string test)
{
    try { await action(); }
    catch (Exception e) when (e is IOException or UnauthorizedAccessException or InvalidDataException or CryptographicException or JsonException or InvalidOperationException)
    {
        Console.WriteLine("PASS " + test + " rejected (" + e.GetType().Name + ")");
        return;
    }
    throw new Exception("Unexpected success " + test);
}
Task Import(string fault="", string? update=null)
{
    string edition = update ?? "1.2.1.404rust";
    string bundle = "Nespamfix-" + edition + "-win-x64";
    string path=Path.Combine(root, bundle+".zip");
    using(var file = File.Create(path))
    using(var zip = new ZipArchive(file,ZipArchiveMode.Create))
    {
        void Put(string name, byte[] bytes)
        {
            using var part=zip.CreateEntry(bundle+"/"+name).Open();
            part.Write(bytes);
        }
        Put("NespamfixRust.exe",peer);
        if(fault!="no-marker") Put("classic-bridge-v1.json",JsonSerializer.SerializeToUtf8Bytes(
            new {protocol=1,tag="v"+edition,returnToClassic=fault!="one-way"}));
        if(fault=="duplicate") Put("NESPAMFIXRUST.exe",[]);
        if(fault=="bad-path") Put("../bad",[]);
    }
    byte[] hash=SHA256.HashData(File.ReadAllBytes(path));
    if(fault=="changed") hash[0]^=1;
    var asset = New("UpdateService+ReleaseAsset", bundle+".zip", new Uri("https://example.invalid/"+bundle+".zip"), new FileInfo(path).Length, hash);
    var offer = New("UpdateService+ReleaseCheck",edition,asset,"");
    var download = New("UpdateService+VerifiedDownload",path,hash);
    return update == null ? (Task)Call(bridge,"ActivateAsync",offer,download,names,new[] { "zapret", "tgwsproxy" },CancellationToken.None)!
        : (Task)Call(bridge,"UpdateRustAsync",offer,download,CancellationToken.None)!;
}
Task Return() => (Task)Call(bridge,"ReturnAsync",CancellationToken.None)!;
Task Launch(string? action=null) => (Task)Call(bridge,"LaunchAsync",action,CancellationToken.None)!;
string Folder()
{
    var package=Call(bridge,"Read")!;
    return (string)Call(package,"Folder",editions)!;
}
try
{
    Seed();
    foreach(string fault in new[]{"changed","no-marker","one-way","bad-path","duplicate","crash","stale","no-ack"})
    {
        Fault(fault);
        await Reject(()=>Import(fault),fault);
        if(File.Exists(marker)||!Same())throw new Exception("Activation changed state on "+fault);
    }
    Check(!File.Exists(Path.Combine(editions,"bad")), "failed imports keep original Classic and no active marker");
    Fault("");
    await Import();
    string folder = Folder();
    var cipher = File.ReadAllBytes(Path.Combine(folder,"classic.dat"));
    Check(Same() && File.Exists(marker) && !Encoding.UTF8.GetString(cipher).Contains("subscription.invalid"),"encrypted profile accepted by Rust, Classic unchanged");
    var beforeUpdate = File.ReadAllBytes(marker);
    await Reject(()=>Import(update:"1.2.1.404rust"),"same Rust revision");
    Fault("no-ack");
    await Reject(()=>Import(update:"1.2.1.405rust"),"unconfirmed Rust update");
    Check(beforeUpdate.SequenceEqual(File.ReadAllBytes(marker)), "failed Rust update kept active choice");
    Fault("");
    await Import(update:"1.2.1.405rust");
    Check(Folder()==folder && File.ReadAllText(marker).Contains("1.2.1.405rust") &&
        cipher.SequenceEqual(File.ReadAllBytes(Path.Combine(folder,"classic.dat"))), "Rust 404 to 405 retains the Classic snapshot");
    await Reject(()=>Import(update:"1.2.1.404rust"),"Rust downgrade");
    foreach(var flag in new[]{"--startup","--vpn", "--unknown"})
    {
        await Launch(flag);
        Check(File.ReadAllText(Path.Combine(root,"action"))==(flag=="--unknown"?"manual":flag),"dispatch "+flag);
    }
    foreach(string fault in new[]{"traversal","bad-vpn","crash"})
    {
        Fault(fault);
        await Reject(Return,"return "+fault);
        if(!Same()||!File.Exists(marker))throw new Exception("Profile overwritten");
    }
    Fault("");
    File.AppendAllText(PathFor(settings)," ");
    await Reject(Return,"concurrent edits");
    Seed();
    using(var locked=File.Open(PathFor(vpn),FileMode.Open,FileAccess.Read,FileShare.Read))
        await Reject(Return,"locked file during commit");
    Check(Same() && !File.Exists(Path.Combine(folder,"undo.dat")), "locked profile does not prevent rollback");
    File.Copy(Path.Combine(folder,"classic.dat"), Path.Combine(folder,"undo.dat"));
    File.WriteAllText(PathFor(settings),"{}");
    await Launch();
    Check(Same() && !File.Exists(Path.Combine(folder,"undo.dat")), "recovery after interrupted profile write");
    await Return();
    using var prefs=JsonDocument.Parse(File.ReadAllBytes(PathFor(settings)));
    using var active=JsonDocument.Parse(Plain(vpn));
    Check(!File.Exists(marker) && active.RootElement.GetProperty("ActiveServer").GetString()=="test-server-b" &&
        active.RootElement.GetProperty("Applications").GetArrayLength()==1 && active.RootElement.GetProperty("KillSwitchEnabled").GetBoolean(),
        "fresh server and application selection returned with protection");
    Check(prefs.RootElement.GetProperty("uiSoundsVolume").GetDouble()==0.65 &&
        prefs.RootElement.GetProperty("userValue").GetString()=="пример" && File.Exists(PathFor("appdata/dns_catalog.json")),
        "modified setting, unknown Classic fields and new DNS file");
    await Import();
    File.WriteAllText(Path.Combine(Folder(),"client","extra.dll"),"changed");
    await Reject(()=>Launch(),"modified installed tree");
    Call(bridge,"RecoverClassic");
    Check(!File.Exists(marker)&&File.Exists(Path.Combine(folder,"classic.dat")), "second switch and offline recovery without running damaged package");
}
finally
{
    if (Directory.GetParent(root)!.FullName.Equals(Path.TrimEndingDirectorySeparator(Path.GetTempPath()),StringComparison.OrdinalIgnoreCase) &&
        Path.GetFileName(root).StartsWith("EditionChecks-",StringComparison.Ordinal))
        Directory.Delete(root,true);
}
