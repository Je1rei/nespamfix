using System.Net.Http;
using System.Net;
using System.Diagnostics;
using System.Reflection;
using System.IO;
using System.Security.Cryptography;
using System.Text.Json;
using System.Runtime.InteropServices;
using System.Text;

internal sealed class ReleaseFixture(string file, string url, byte[] metadata):HttpMessageHandler {
    public int Downloads;
    protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage req, CancellationToken token){
        var uri=req.RequestUri!.AbsoluteUri;
        HttpContent payload;
        if(uri==url){
            Downloads++;
            payload=new StreamContent(File.OpenRead(file));
            payload.Headers.ContentLength=new FileInfo(file).Length;
        }else if(uri=="https://api.github.com/repos/Je1rei/nespamfix/releases/latest"){
            payload=new ByteArrayContent(metadata);
        }else throw new InvalidDataException(uri);
        return Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK){RequestMessage=req,Content=payload});
    }
    internal static async Task<(object offer,object download)> Accept(Type service,string version,string work,Action<bool,string> check){
        bool rust=version.EndsWith("rust");
        string zip="Nespamfix-"+version+"-win-x64.zip", file=Path.Combine(work,zip);
        string url="https://github.com/Je1rei/nespamfix/releases/download/v"+version+"/"+zip;
        string digest=Convert.ToHexString(SHA256.HashData(File.ReadAllBytes(file)));
        var data=new{tag_name="v"+version,draft=false,prerelease=rust,body=rust?"<!-- nespamfix:classic-bridge-v1 -->":"",
          assets=new[]{new{name=zip,state="uploaded",browser_download_url=url,size=new FileInfo(file).Length,digest="sha256:"+digest.ToLowerInvariant()}}};
        using var fixture=new ReleaseFixture(file,url,JsonSerializer.SerializeToUtf8Bytes(data));
        using var http=new HttpClient(fixture);
        const BindingFlags flags=BindingFlags.Static|BindingFlags.Public|BindingFlags.NonPublic;
        object Invoke(string method,params object?[] args)=>service.GetMethod(method,flags)!.Invoke(null,args)!;
        static object? Prop(object o,string key)=>o.GetType().GetProperty(key)!.GetValue(o);
        async Task<object> Run(string method,params object?[] args){
            var t=(Task)Invoke(method,args);await t;return Prop(t,"Result")!;
        }
        object offer;
        if(rust){
            using var doc=JsonDocument.Parse(JsonSerializer.SerializeToUtf8Bytes(new[]{data}));
            offer=Invoke("FindRustRelease",doc.RootElement,false);
            var stable=Invoke("FindRustRelease",doc.RootElement,true);
            check(Prop(stable,"Asset")==null && !(bool)Invoke("ShouldInvite",offer,null) &&
                (bool)Invoke("SameOffer",offer,Invoke("FindRustRelease",doc.RootElement,false)),"manual preview only, matching offer");
        }else offer=await Run("ReadLatestAsync",http,"1.2.1.403",CancellationToken.None);
        check((string)Prop(offer,"Version")! ==version && Prop(offer,"Asset")!=null,"selected "+version+" "+Prop(offer,"Error"));
        string dir=Path.Combine(work,"cache-"+Guid.NewGuid().ToString("N"));
        var result=await Run("GetArchiveAsync",http,Prop(offer,"Asset"),dir,CancellationToken.None,null,null,null);
        check(fixture.Downloads==1&&Convert.ToHexString(SHA256.HashData(File.ReadAllBytes(Path.Combine(dir,zip))))==digest,"fresh verified download "+digest);
        return (offer,result);
    }
}
internal static class RecoveryDialog {
    delegate bool Callback(nint h,nint arg);
    [DllImport("user32")]static extern bool EnumWindows(Callback callback,nint arg);
    [DllImport("user32")]static extern uint GetWindowThreadProcessId(nint h,out uint pid);
    [DllImport("user32",CharSet=CharSet.Unicode)]static extern int GetWindowText(nint h,StringBuilder text,int n);
    [DllImport("user32")]static extern nint GetDlgItem(nint h,int id);
    [DllImport("user32")]static extern bool PostMessage(nint h,int m,nint w,nint l);
    public static bool Answer(Func<bool> open,bool yes,string title){
        Exception? error=null;
        bool answered=false, result=false;
        var thread=new Thread(()=>{try{result=open();}catch(Exception e){error=e;}});
        thread.IsBackground=true;thread.SetApartmentState(ApartmentState.STA);thread.Start();
        for(int i=0;i<350&&!thread.Join(100);i++){
            if(answered)continue;
            EnumWindows((h,_)=>{
                GetWindowThreadProcessId(h,out var pid);
                if(pid!=Environment.ProcessId)return true;
                var text=new StringBuilder(160);GetWindowText(h,text,160);
                int id=yes?6:7;
                if(text.ToString()==title&&GetDlgItem(h,id)!=0){answered=PostMessage(h,0x111,id,GetDlgItem(h,id));return false;}
                return true;
            },0);
        }
        if(error!=null)throw error;
        if(!answered||thread.IsAlive)throw new Exception("Missing expected dialog "+title);
        return result;
    }
}
