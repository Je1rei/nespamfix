using System.IO;
using System.Reflection;
using System.Text.Json;
using System.Xml.Linq;

// Called only after the harness has checked machine, elevation and test path.
internal static class AutostartChecks
{
    internal static void Run(string work, Type service, Action<bool,string> check)
    {
        const BindingFlags flags = BindingFlags.Static | BindingFlags.NonPublic;
        var name = new DirectoryInfo(work).Name + "-ClassicLogin";
        var profile = Path.Combine(work, "test-settings.json");
        var exe = Path.Combine(work, "Nespamfix.exe");
        string? Read() => (string?)service.GetMethod("Read",flags)!.Invoke(null,[name]);
        bool Sync() => (bool)service.GetMethod("Reconcile",flags)!.Invoke(null,[name,exe,profile])!;
        void Save(bool app, bool vpn, bool enabled = true) => File.WriteAllBytes(profile,
            JsonSerializer.SerializeToUtf8Bytes(new { autostartApp=app, autostartVpn=vpn, enableVpn=enabled }));
        dynamic scheduler = Activator.CreateInstance(Type.GetTypeFromProgID("Schedule.Service",true)!)!;
        scheduler.Connect();
        dynamic folder = scheduler.GetFolder(@"\");
        check(Read() is null, "unique guest task absent");
        try
        {
            Save(false,false);
            check(Sync() && Read() is null,"no task when both choices are off");
            Save(true,false);
            check(Sync() && Read()==exe,"app login creates verified task");
            var xml = XElement.Parse((string)folder.GetTask(name).Xml);
            XNamespace ns = xml.Name.Namespace;
            check(xml.Descendants(ns+"LogonTrigger").Count()==1 &&
                  xml.Descendants(ns+"Arguments").Single().Value=="--autostart" &&
                  xml.Descendants(ns+"LogonType").Single().Value=="InteractiveToken" &&
                  xml.Descendants(ns+"RunLevel").Single().Value=="HighestAvailable","interactive logon and correct action");
            Save(false,true);
            check(Sync() && Read()==exe,"VPN alone keeps task");
            Save(false,true,false);
            check(Sync() && Read() is null,"disabled VPN releases task");
            Save(false,true);
            check(Sync() && Read()==exe,"VPN alone recreates missing task");
            File.WriteAllText(profile,"{");
            check(!Sync() && Read()==exe,"unreadable profile leaves task intact");
            File.WriteAllText(profile,"{}");
            check(!Sync() && Read()==exe,"missing choices leave task intact");
            File.Delete(profile);
            check(!Sync() && Read()==exe,"missing profile leaves task intact");
            Save(false,false);
            check(Sync() && Read() is null,"stale same-installation task removed");
            check(Sync() && Read() is null,"second reconciliation is idempotent");
            var other = Path.Combine(work,"Other","Nespamfix.exe");
            Directory.CreateDirectory(Path.GetDirectoryName(other)!);
            File.Copy(exe,other);
            xml.Descendants(ns+"Command").Single().Value=other;
            void Register() => folder.RegisterTask(name,xml.ToString(),2,null,null,3,null);
            Register();
            check(!Sync() && Read()==other,"another installation left alone");
            folder.DeleteTask(name,0);
            xml.Descendants(ns+"Command").Single().Value=exe;
            xml.Descendants(ns+"Arguments").Single().Value="--vpn";
            Register();
            check(!Sync() && Read()=="","unexpected command is not deleted");
            Save(true,false);
            check(!Sync() && Read()=="" && ((string)folder.GetTask(name).Xml).Contains("--vpn"),
                  "unexpected command is not overwritten");
        }
        finally
        {
            if (Read()!=null) folder.DeleteTask(name,0);
        }
        check(Read() is null,"test task removed");
    }
}
