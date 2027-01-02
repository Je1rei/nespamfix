// Lab worker for the 402 ProxyBridge ABI. The Rust supervisor owns the
// session, configuration, selected names and lifetimes. No WPF or .NET.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <winsock2.h>
#include <windows.h>
#include <iphlpapi.h>
#include <netfw.h>
#include <wrl/client.h>
#include <bcrypt.h>
#include <oleauto.h>
#include <algorithm>
#include <array>
#include <filesystem>
#include <iostream>
#include <stdexcept>
#include <string>
#include <vector>
#pragma comment(lib,"iphlpapi.lib")
#pragma comment(lib,"bcrypt.lib")
#pragma comment(lib,"ole32.lib")
#pragma comment(lib,"oleaut32.lib")
#pragma comment(lib,"ws2_32.lib")
using Microsoft::WRL::ComPtr;
namespace fs=std::filesystem;
using std::wstring;
using std::string;
namespace {
void require(bool ok,const char* error="FAIL"){if(!ok) throw std::runtime_error(error);}
void checked(HRESULT hr){require(SUCCEEDED(hr),"FIREWALL");}
struct Bstr {
    BSTR data=nullptr;
    Bstr()=default;
    explicit Bstr(const wstring &s):data(SysAllocString(s.c_str())){require(data!=nullptr);}
    Bstr(const Bstr&)=delete;
    ~Bstr(){SysFreeString(data);}
    operator BSTR() const{return data;}
    bool is(const wchar_t* s)const{return data&&_wcsicmp(data,s)==0;}
};
struct Handle {
    HANDLE value{};
    ~Handle(){if(value && value!=INVALID_HANDLE_VALUE) CloseHandle(value);}
};
struct Com {
    Com(){checked(CoInitializeEx(nullptr,COINIT_MULTITHREADED));}
    ~Com(){CoUninitialize();}
};
std::wstring path(){
    wchar_t buffer[MAX_PATH]{};
    auto n=GetModuleFileNameW(nullptr,buffer,MAX_PATH);
    require(n>0&&n<MAX_PATH);return buffer;
}
std::string utf(const wstring& s){
    auto n=WideCharToMultiByte(CP_UTF8,WC_ERR_INVALID_CHARS,s.data(),int(s.size()),nullptr,0,nullptr,nullptr);
    require(n>0&&n<24576);string out(n,' ');
    require(WideCharToMultiByte(CP_UTF8,WC_ERR_INVALID_CHARS,s.data(),int(s.size()),out.data(),n,nullptr,nullptr)==n);
    return out;
}
// Match the upstream preflight name, and verify both owner and group
// before removing anything. No rule belonging to another path is reused.
struct Firewall {
    ComPtr<INetFwRules> rules;
    const wstring worker=path();
    const wchar_t* group=L"Nespamfix Rust 402 relay";
    const wchar_t* label=L"Nespamfix Rust 402 local transport";
    wstring tcp,udp;
    Firewall(){
        ComPtr<INetFwPolicy2> policy;
        checked(CoCreateInstance(__uuidof(NetFwPolicy2),nullptr,CLSCTX_INPROC_SERVER,IID_PPV_ARGS(&policy)));
        checked(policy->get_Rules(&rules));
        UINT32 hash=2166136261u;
        for(auto c:worker) hash=(hash^UINT32(c>='A'&&c<='Z'?c+32:c))*16777619u;
        wchar_t name[60]{};swprintf_s(name,L"ProxyBridge relay %08x",hash);
        tcp=name;udp=tcp+L" [Nespamfix Rust UDP]";
    }
    void remove(const wstring& name){
        Bstr n(name);
        ComPtr<INetFwRule> rule;
        const HRESULT result=rules->Item(n,&rule);
        if(result==HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND))return;
        checked(result);require(rule!=nullptr,"FIREWALL");
        Bstr app,g,d;
        checked(rule->get_ApplicationName(&app.data));checked(rule->get_Grouping(&g.data));checked(rule->get_Description(&d.data));
        require(app.is(worker.c_str())&&g.is(group)&&d.is(label),"RULE_CONFLICT");
        checked(rules->Remove(n));
    }
    void add(const wstring& name,long proto,const wchar_t* port){
        remove(name);
        ComPtr<INetFwRule> r;
        checked(CoCreateInstance(__uuidof(NetFwRule),nullptr,CLSCTX_INPROC_SERVER,IID_PPV_ARGS(&r)));
        checked(r->put_Name(Bstr(name)));checked(r->put_Grouping(Bstr(group)));
        checked(r->put_Description(Bstr(label)));checked(r->put_ApplicationName(Bstr(worker)));
        checked(r->put_Protocol(proto));checked(r->put_LocalPorts(Bstr(port)));
        checked(r->put_Direction(NET_FW_RULE_DIR_IN));checked(r->put_Action(NET_FW_ACTION_ALLOW));
        checked(r->put_Profiles(NET_FW_PROFILE2_ALL));checked(r->put_EdgeTraversal(VARIANT_FALSE));
        checked(r->put_Enabled(VARIANT_TRUE));checked(rules->Add(r.Get()));
    }
    ~Firewall(){try{remove(tcp);}catch(...){} try{remove(udp);}catch(...){}}
};
void verify(Handle& file,const fs::path& p,const char *expected){
    file.value=CreateFileW(p.c_str(),GENERIC_READ,FILE_SHARE_READ,nullptr,OPEN_EXISTING,FILE_ATTRIBUTE_NORMAL,nullptr);
    require(file.value!=INVALID_HANDLE_VALUE,"PACKAGE");
    LARGE_INTEGER size{};require(GetFileSizeEx(file.value,&size)&&size.QuadPart>0&&size.QuadPart<16000000,"PACKAGE");
    std::vector<BYTE> bytes(size_t(size.QuadPart));DWORD count{};
    require(ReadFile(file.value,bytes.data(),DWORD(bytes.size()),&count,nullptr)&&count==bytes.size(),"PACKAGE");
    BYTE hash[32]{};require(BCryptHash(BCRYPT_SHA256_ALG_HANDLE,nullptr,0,bytes.data(),count,hash,32)==0,"PACKAGE");
    const char* hex="0123456789ABCDEF";
    for(size_t i=0;i<32;++i)require(hex[hash[i]>>4]==expected[i*2]&&hex[hash[i]&15]==expected[i*2+1],"PACKAGE");
}
bool owns(bool tcp){
    DWORD size=0;
    auto read=[&](void* out){return tcp?GetExtendedTcpTable(out,&size,FALSE,AF_INET,TCP_TABLE_OWNER_PID_LISTENER,0)
                                    :GetExtendedUdpTable(out,&size,FALSE,AF_INET,UDP_TABLE_OWNER_PID,0);};
    if(read(nullptr)!=ERROR_INSUFFICIENT_BUFFER||size<4||size>16*1024*1024)return false;
    std::vector<DWORD> buf((size+3)/4);
    if(read(buf.data())!=0)return false;
    size_t stride=tcp?6:3;
    if(buf[0]>(buf.size()-1)/stride)return false;
    for(size_t i=0;i<buf[0];++i){
        auto row=buf.data()+1+i*stride;
        if(row[stride-1]==GetCurrentProcessId()&&ntohs(USHORT(row[tcp?2:1]))==(tcp?34010:34011))return true;
    }
    return false;
}
template<typename T>T method(HMODULE dll,const char* name){
    auto proc=GetProcAddress(dll,name);require(proc!=nullptr,"PACKAGE");return reinterpret_cast<T>(proc);
}
using AddProxy=unsigned(__cdecl*)(int,const char*,USHORT,const char*,const char*,bool);
using AddRule=unsigned(__cdecl*)(const char*,const char*,const char*,const char*,int,int,unsigned,bool);
using EditRule=bool(__cdecl*)(unsigned,const char*,const char*,const char*,const char*,int,int,unsigned,bool);
using Switch=bool(__cdecl*)();
struct Bridge{
    Switch stop=nullptr;
    ~Bridge(){if(stop)stop();}
};
// Derive the exact portable client path. Never accept a process list or
// wildcard from an environment variable or an editable selection file.
fs::path telegramPath(){
    wchar_t slot[25]{};
    auto n=GetEnvironmentVariableW(L"NESPAMFIX_RELAY_SLOT",slot,25);
    require(n==24&&std::wstring(slot,n).find_first_not_of(L"0123456789abcdef")==std::wstring::npos,"SLOT");
    // The pinned client can be in a different slot from the active profile
    // after an update. Accept only the profile ID, never a path or a rule.
    if(std::wstring(slot)==L"436c61737369632d76312e30"){
        wchar_t id[33]{};
        auto count=GetEnvironmentVariableW(L"NESPAMFIX_RELAY_PROFILE",id,33);
        require(count==32&&wstring(id,count).find_first_not_of(L"0123456789abcdef")==wstring::npos,"PROFILE");
        auto client=fs::path(path()).parent_path().parent_path();
        auto owner=client.parent_path().parent_path();
        require(client.filename()==L"client"&&owner.parent_path().filename()==L"Nespamfix Editions","PROFILE");
        return owner/id/L"profile"/L"Runs"/slot/L"Components"/L"TgWsProxy"/L"TgWsProxy.exe";
    }
    std::vector<wchar_t> local(32768);
    auto len=GetEnvironmentVariableW(L"LOCALAPPDATA",local.data(),DWORD(local.size()));
    require(len>0&&len<local.size(),"PROFILE");
    fs::path home=local.data();
    require(home.is_absolute()&&home.native().find_first_of(L";*?,\"\r\n")==std::wstring::npos,"PROFILE");
    return home/L"NespamfixRust402"/L"Runs"/slot/L"Components"/L"TgWsProxy"/L"TgWsProxy.exe";
}
void run(){
    string cmd,mode,apps;
    require(bool(std::getline(std::cin,cmd)));
    if(cmd=="proxy-path"){
        std::cout<<utf(telegramPath().wstring())<<std::endl;
        return;
    }
    Handle mutex{CreateMutexW(nullptr,FALSE,L"Global\\NespamfixVpnRelay")};
    require(mutex.value!=nullptr,"BUSY");
    auto lock=WaitForSingleObject(mutex.value,0);
    require(lock==WAIT_OBJECT_0||lock==WAIT_ABANDONED,"BUSY");
    Com com;Firewall fw;
    if(cmd=="cleanup")return;
    require(cmd=="start");
    string portText;
    require(std::getline(std::cin,mode)&&std::getline(std::cin,portText)&&std::getline(std::cin,apps));
    bool only=mode=="only";
    require(only||mode=="except");
    int port=std::stoi(portText);require(port>=1024&&port<=65535);
    auto safe=[](const string& s){return !s.empty()&&s.size()<24576&&s.find_first_of("*?,\"\r\n")==string::npos&&s.find('\0')==string::npos;};
    require(safe(apps),"APPS");
    const fs::path root=fs::path(path()).parent_path();
    const auto dir=root/L"ProxyBridge";
    Handle files[3];
    verify(files[0],dir/L"ProxyBridgeCore.dll","8C32768DBFA2B89F13F36E038205617D11EEA81D871351987A7F0C35C7D63465");
    verify(files[1],dir/L"WinDivert.dll","C1E060EE19444A259B2162F8AF0F3FE8C4428A1C6F694DCE20DE194AC8D7D9A2");
    verify(files[2],dir/L"WinDivert64.sys","8DA085332782708D8767BCACE5327A6EC7283C17CFB85E40B03CD2323A90DDC2");
    auto dll=LoadLibraryExW((dir/L"ProxyBridgeCore.dll").c_str(),nullptr,LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR|LOAD_LIBRARY_SEARCH_SYSTEM32);
    require(dll!=nullptr,"PACKAGE");
    auto config=method<AddProxy>(dll,"ProxyBridge_AddProxyConfig");
    auto rule=method<AddRule>(dll,"ProxyBridge_AddRule");
    auto edit=method<EditRule>(dll,"ProxyBridge_EditRule");
    auto start=method<Switch>(dll,"ProxyBridge_Start");
    fw.add(fw.tcp,NET_FW_IP_PROTOCOL_TCP,L"34010");fw.add(fw.udp,NET_FW_IP_PROTOCOL_UDP,L"34011");
    unsigned proxy=config(1,"127.0.0.1",USHORT(port),"","",false);require(proxy!=0);
    auto add=[&](const string& exe,const char* hosts,const char* ports,bool via){
        auto id=rule(exe.c_str(),hosts,ports,"*",2,via?0:1,via?proxy:0,false);
        require(id!=0,"RULE");return id;
    };
    auto services=utf((root/L"Xray/xray.exe").wstring()+L";"+telegramPath().wstring()+L";"+path());
    wchar_t classic[2]{};
    if(GetEnvironmentVariableW(L"NESPAMFIX_CLASSIC_TG",classic,2)==1&&classic[0]==L'1')
        services+=R"(;C:\Nespamfix\Zapret\TgWsProxy.exe)";
    std::replace(services.begin(),services.end(),'/','\\');
    require(safe(services));
    add(services,"*","*",false);
    auto id=add(apps,"*","*",only);
#if defined(LAB_SCOPED_EXCEPT_TEST)
    // Only the isolated VM integration binary includes this branch.
    // Send unrelated processes straight through, including the SSH control channel.
    if(!only){
        add("*","198.51.100.10","*",true);
        add("*","*","*",false);
    }else
#endif
    {
    if(!only){
        add("*","*","53",true);
        add("*","0.0.0.0/8;127.0.0.0/8;10.0.0.0/8;169.254.0.0/16;172.16.0.0/12;192.168.0.0/16;224.0.0.0/4;255.255.255.255;::1;fc00::/7;fe80::/10;ff00::/8","*",false);
    }
    add("*","*","*",!only);
    }
    Bridge bridge{method<Switch>(dll,"ProxyBridge_Stop")};
    require(start(),"START");
    for(int i=0;i<60&&!(owns(true)&&owns(false));++i)Sleep(100);
    require(owns(true)&&owns(false),"PORTS");
    std::cout<<"OK"<<std::endl;
    while(std::getline(std::cin,cmd)&&cmd!="stop"){
        require(safe(cmd)&&edit(id,cmd.c_str(),"*","*","*",2,only?0:1,only?proxy:0,false),"UPDATE");
        std::cout<<"UPDATED"<<std::endl;
    }
}
}
int main(){
    try{run();return 0;}catch(const std::exception& e){std::cout<<e.what()<<std::endl;return 1;}
}

