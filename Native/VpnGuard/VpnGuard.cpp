#define WIN32_LEAN_AND_MEAN
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
#include <iphlpapi.h>
#include <fwpmu.h>
#include <sddl.h>
#include <algorithm>
#include <array>
#include <iostream>
#include <memory>
#include <stdexcept>
#include <string>
#include <vector>
#include <cwctype>

#pragma comment(lib, "fwpuclnt.lib")
#pragma comment(lib, "iphlpapi.lib")
#pragma comment(lib, "advapi32.lib")
#pragma comment(lib, "ws2_32.lib")

namespace {
const GUID SubLayer = {0x9aca9baa, 0x4ab3, 0x48ce, {0x8e, 0xcf, 0x80, 0x7d, 0xea, 0x15, 0x40, 0xf3}};
const std::array<GUID, 4> Layers = {
    FWPM_LAYER_ALE_AUTH_CONNECT_V4, FWPM_LAYER_ALE_AUTH_CONNECT_V6,
    FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V4, FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V6,
};

struct WfpError : std::exception {
    DWORD code;
    explicit WfpError(DWORD error) : code(error) {}
};

void Check(DWORD code) {
    if (code != ERROR_SUCCESS) throw WfpError(code);
}

class Engine {
public:
    HANDLE handle = nullptr;
    explicit Engine(bool dynamic = false) {
        FWPM_SESSION0 session{};
        session.displayData.name = const_cast<wchar_t*>(L"Nespamfix VPN");
        session.flags = dynamic ? FWPM_SESSION_FLAG_DYNAMIC : 0;
        session.txnWaitTimeoutInMSec = 5000;
        Check(FwpmEngineOpen0(nullptr, RPC_C_AUTHN_WINNT, nullptr, &session, &handle));
    }
    ~Engine() { if (handle) FwpmEngineClose0(handle); }
    Engine(const Engine&) = delete;
    Engine& operator=(const Engine&) = delete;
};

class Transaction {
    HANDLE engine;
    bool committed = false;
public:
    explicit Transaction(HANDLE handle) : engine(handle) { Check(FwpmTransactionBegin0(engine, 0)); }
    ~Transaction() { if (!committed) FwpmTransactionAbort0(engine); }
    void Commit() { Check(FwpmTransactionCommit0(engine)); committed = true; }
};

void MakeSubLayer(HANDLE handle) {
    FWPM_SUBLAYER0 sub{};
    sub.subLayerKey = SubLayer;
    sub.displayData.name = const_cast<wchar_t*>(L"Nespamfix VPN kill switch");
    sub.flags = FWPM_SUBLAYER_FLAG_PERSISTENT;
    sub.weight = 0xff00;
    DWORD code = FwpmSubLayerAdd0(handle, &sub, nullptr);
    if (code != FWP_E_ALREADY_EXISTS) Check(code);
}

std::vector<UINT64> ExistingRules(HANDLE handle, bool persistentOnly = false) {
    HANDLE enumeration = nullptr;
    Check(FwpmFilterCreateEnumHandle0(handle, nullptr, &enumeration));
    std::vector<UINT64> ids;
    try {
        for (;;) {
            FWPM_FILTER0** entries = nullptr;
            UINT32 count = 0;
            Check(FwpmFilterEnum0(handle, enumeration, 128, &entries, &count));
            for (UINT32 i = 0; i < count; ++i)
                if (IsEqualGUID(entries[i]->subLayerKey, SubLayer) &&
                    (!persistentOnly || (entries[i]->flags & FWPM_FILTER_FLAG_PERSISTENT) != 0))
                    ids.push_back(entries[i]->filterId);
            FwpmFreeMemory0(reinterpret_cast<void**>(&entries));
            if (count < 128) break;
        }
    } catch (...) {
        FwpmFilterDestroyEnumHandle0(handle, enumeration);
        throw;
    }
    Check(FwpmFilterDestroyEnumHandle0(handle, enumeration));
    return ids;
}

bool IsArmed(HANDLE handle) {
    for (auto id : ExistingRules(handle)) {
        FWPM_FILTER0* filter = nullptr;
        DWORD status = FwpmFilterGetById0(handle, id, &filter);
        if (status == FWP_E_FILTER_NOT_FOUND) continue;
        Check(status);
        bool block = filter->action.type == FWP_ACTION_BLOCK &&
                     (filter->flags & FWPM_FILTER_FLAG_PERSISTENT) != 0;
        FwpmFreeMemory0(reinterpret_cast<void**>(&filter));
        if (block) return true;
    }
    return false;
}

void Put(HANDLE handle, const GUID& layer, bool allow, UINT8 weight, bool persistent,
         std::vector<FWPM_FILTER_CONDITION0> conditions) {
    FWPM_FILTER0 filter{};
    filter.displayData.name = const_cast<wchar_t*>(allow ? L"Nespamfix VPN allow" : L"Nespamfix VPN block");
    filter.flags = persistent ? FWPM_FILTER_FLAG_PERSISTENT : 0;
    filter.layerKey = layer;
    filter.subLayerKey = SubLayer;
    filter.weight.type = FWP_UINT8;
    filter.weight.uint8 = weight;
    filter.action.type = allow ? FWP_ACTION_PERMIT : FWP_ACTION_BLOCK;
    filter.numFilterConditions = static_cast<UINT32>(conditions.size());
    filter.filterCondition = conditions.data();
    Check(FwpmFilterAdd0(handle, &filter, nullptr, nullptr));
}

FWPM_FILTER_CONDITION0 AppCondition(FWP_BYTE_BLOB* blob, FWP_MATCH_TYPE match) {
    FWPM_FILTER_CONDITION0 condition{};
    condition.fieldKey = FWPM_CONDITION_ALE_APP_ID;
    condition.matchType = match;
    condition.conditionValue.type = FWP_BYTE_BLOB_TYPE;
    condition.conditionValue.byteBlob = blob;
    return condition;
}

void PutAppName(HANDLE handle, std::wstring name, bool allow) {
    if (name.size() < 5 || name.find_first_of(L"\\/:") != std::wstring::npos)
        throw std::invalid_argument("Invalid executable name");
    for (auto& ch : name) ch = static_cast<wchar_t>(std::towlower(ch));
    if (!name.ends_with(L".exe")) throw std::invalid_argument("Expected executable name");
    name = L"\\" + name;
    FWP_BYTE_BLOB blob{static_cast<UINT32>((name.size() + 1) * sizeof(wchar_t)),
                       reinterpret_cast<UINT8*>(name.data())};
    for (const auto& layer : Layers)
        Put(handle, layer, allow, allow ? 12 : 4, true, {AppCondition(&blob, FWP_MATCH_PREFIX)});
}

void PutPath(HANDLE handle, const wchar_t* path, bool allow, UINT8 weight) {
    FWP_BYTE_BLOB* appId = nullptr;
    Check(FwpmGetAppIdFromFileName0(path, &appId));
    try {
        for (const auto& layer : Layers)
            Put(handle, layer, allow, weight, true, {AppCondition(appId, FWP_MATCH_EQUAL)});
    } catch (...) {
        FwpmFreeMemory0(reinterpret_cast<void**>(&appId));
        throw;
    }
    FwpmFreeMemory0(reinterpret_cast<void**>(&appId));
}

struct LocalMemory {
    void operator()(void* value) const noexcept { LocalFree(value); }
};

class SystemDns {
    FWP_BYTE_BLOB* appId = nullptr;
    std::unique_ptr<void, LocalMemory> serviceDescriptor;
    FWP_BYTE_BLOB descriptorBlob{};
public:
    SystemDns() {
        std::array<BYTE, SECURITY_MAX_SID_SIZE> sid{};
        std::array<wchar_t, 256> domain{};
        DWORD sidSize = static_cast<DWORD>(sid.size());
        DWORD domainSize = static_cast<DWORD>(domain.size());
        SID_NAME_USE usage{};
        if (!LookupAccountNameW(nullptr, L"NT SERVICE\\Dnscache", sid.data(), &sidSize,
                                domain.data(), &domainSize, &usage))
            Check(GetLastError());
        wchar_t* sidText = nullptr;
        if (!ConvertSidToStringSidW(sid.data(), &sidText)) Check(GetLastError());
        std::unique_ptr<wchar_t, LocalMemory> sidTextOwner(sidText);
        auto sddl = std::wstring(L"O:SYG:SYD:(A;;CCRC;;;") + sidText + L")";
        PSECURITY_DESCRIPTOR sd = nullptr;
        ULONG size = 0;
        if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.c_str(), SDDL_REVISION_1, &sd, &size))
            Check(GetLastError());
        serviceDescriptor.reset(sd);
        descriptorBlob = {size, static_cast<UINT8*>(sd)};

        std::array<wchar_t, MAX_PATH> systemFolder{};
        const auto length = GetSystemDirectoryW(systemFolder.data(), static_cast<UINT>(systemFolder.size()));
        if (length == 0) Check(GetLastError());
        if (length >= systemFolder.size()) throw std::runtime_error("System directory is too long");
        const auto path = std::wstring(systemFolder.data()) + L"\\svchost.exe";
        Check(FwpmGetAppIdFromFileName0(path.c_str(), &appId));
    }

    ~SystemDns() { FwpmFreeMemory0(reinterpret_cast<void**>(&appId)); }
    SystemDns(const SystemDns&) = delete;
    SystemDns& operator=(const SystemDns&) = delete;

    std::vector<FWPM_FILTER_CONDITION0> Conditions(UINT8 protocol) {
        FWPM_FILTER_CONDITION0 service{};
        service.fieldKey = FWPM_CONDITION_ALE_USER_ID;
        service.matchType = FWP_MATCH_EQUAL;
        service.conditionValue.type = FWP_SECURITY_DESCRIPTOR_TYPE;
        service.conditionValue.sd = &descriptorBlob;

        FWPM_FILTER_CONDITION0 port{};
        port.fieldKey = FWPM_CONDITION_IP_REMOTE_PORT;
        port.matchType = FWP_MATCH_EQUAL;
        port.conditionValue.type = FWP_UINT16;
        port.conditionValue.uint16 = 53;

        FWPM_FILTER_CONDITION0 transport{};
        transport.fieldKey = FWPM_CONDITION_IP_PROTOCOL;
        transport.matchType = FWP_MATCH_EQUAL;
        transport.conditionValue.type = FWP_UINT8;
        transport.conditionValue.uint8 = protocol;
        return {AppCondition(appId, FWP_MATCH_EQUAL), service, port, transport};
    }
};

constexpr UINT8 OfflineDnsWeight = 10;
constexpr UINT8 ConnectedDnsBlockWeight = 13;
constexpr std::array<UINT8, 2> DnsProtocols = {IPPROTO_UDP, IPPROTO_TCP};

void PermitSystemDnsFallback(HANDLE handle) {
    SystemDns resolver;
    ULONG bytes = 15000;
    std::vector<BYTE> buffer(bytes);
    IP_ADAPTER_ADDRESSES* adapters = nullptr;
    ULONG code = ERROR_BUFFER_OVERFLOW;
    constexpr ULONG flags = GAA_FLAG_SKIP_UNICAST | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST;
    for (int attempt = 0; attempt < 3 && code == ERROR_BUFFER_OVERFLOW; ++attempt) {
        buffer.resize(bytes);
        adapters = reinterpret_cast<IP_ADAPTER_ADDRESSES*>(buffer.data());
        code = GetAdaptersAddresses(AF_UNSPEC, flags, nullptr, adapters, &bytes);
    }
    if (code == ERROR_NO_DATA) return;
    Check(code);
    for (const auto* adapter = adapters; adapter; adapter = adapter->Next) {
        if (adapter->OperStatus != IfOperStatusUp || adapter->IfType == IF_TYPE_SOFTWARE_LOOPBACK ||
            (adapter->FriendlyName && std::wstring(adapter->FriendlyName) == L"Nespamfix VPN")) continue;
        for (auto* server = adapter->FirstDnsServerAddress; server; server = server->Next) {
            const auto* address = server->Address.lpSockaddr;
            if (!address || (address->sa_family != AF_INET && address->sa_family != AF_INET6)) continue;
            FWPM_FILTER_CONDITION0 remote{};
            remote.fieldKey = FWPM_CONDITION_IP_REMOTE_ADDRESS;
            remote.matchType = FWP_MATCH_EQUAL;
            FWP_BYTE_ARRAY16 v6{};
            const bool ipv4 = address->sa_family == AF_INET;
            if (ipv4) {
                remote.conditionValue.type = FWP_UINT32;
                remote.conditionValue.uint32 = ntohl(reinterpret_cast<const sockaddr_in*>(address)->sin_addr.s_addr);
            } else {
                remote.conditionValue.type = FWP_BYTE_ARRAY16_TYPE;
                const auto* source = reinterpret_cast<const sockaddr_in6*>(address);
                std::copy_n(source->sin6_addr.u.Byte, sizeof(v6.byteArray16), v6.byteArray16);
                remote.conditionValue.byteArray16 = &v6;
            }
            for (const auto protocol : DnsProtocols) {
                auto conditions = resolver.Conditions(protocol);
                conditions.push_back(remote);
                Put(handle, Layers[ipv4 ? 0 : 1], true, OfflineDnsWeight, true, conditions);
                Put(handle, Layers[ipv4 ? 2 : 3], true, OfflineDnsWeight, true, conditions);
            }
        }
    }
}

void Arm(const std::wstring& mode, const wchar_t* core, const wchar_t* client,
         int argc, wchar_t** argv, bool commit) {
    if (mode != L"all" && mode != L"only" && mode != L"except")
        throw std::invalid_argument("Unknown mode");
    if (mode == L"only" && argc <= 5) throw std::invalid_argument("Empty app selection");
    Engine engine;
    Transaction txn(engine.handle);
    MakeSubLayer(engine.handle);
    for (auto id : ExistingRules(engine.handle, true)) Check(FwpmFilterDeleteById0(engine.handle, id));
    if (mode != L"only") {
        PutPath(engine.handle, core, true, 14);
        PutPath(engine.handle, client, true, 14);
        for (const auto& layer : Layers) Put(engine.handle, layer, false, 4, true, {});
    }
    if (mode != L"all") {
        const bool allow = mode == L"except";
        for (int i = 5; i < argc; ++i) {
            std::wstring argument = argv[i];
            if (argument == L"--path") {
                if (++i >= argc) throw std::invalid_argument("Missing executable path");
                std::wstring path = argv[i];
                if (path.size() < 7 || path[1] != L':' || path[2] != L'\\')
                    throw std::invalid_argument("Expected a local executable path");
                PutPath(engine.handle, path.c_str(), allow, allow ? 12 : 4);
            } else {
                PutAppName(engine.handle, argument, allow);
            }
        }
    }
    if (mode == L"except" && argc > 5)
        PermitSystemDnsFallback(engine.handle);
    if (commit) txn.Commit();
}

void CALLBACK CoreStopped(void*, BOOLEAN) { ExitProcess(0); }

// Strong-host routing needs a route on the interface of the explicitly bound
// source. Never install a preferred route or introduce a missing address family.
class BoundRoutes {
    std::array<MIB_IPFORWARD_ROW2, 2> rows{};
    std::array<SOCKADDR_INET, 2> targets{};
    std::array<UINT64, 2> original{};
    size_t count = 0;
public:
    ~BoundRoutes() {
        while (count) DeleteIpForwardEntry2(&rows[--count]);
    }
    bool StillIsolated() const {
        for (size_t i = 0; i < count; ++i) {
            MIB_IPFORWARD_ROW2 route{};
            SOCKADDR_INET source{};
            if (GetBestRoute2(nullptr, 0, nullptr, &targets[i], 0, &route, &source) != NO_ERROR ||
                route.InterfaceLuid.Value != original[i]) return false;
        }
        return true;
    }
    void Add(NET_LUID luid, ADDRESS_FAMILY family, const wchar_t* source, const wchar_t* sample) {
        auto address = [family](const wchar_t* text) {
            SOCKADDR_INET ip{};
            ip.si_family = family;
            void* bytes = family == AF_INET ? static_cast<void*>(&ip.Ipv4.sin_addr)
                                           : static_cast<void*>(&ip.Ipv6.sin6_addr);
            if (InetPtonW(family, text, bytes) != 1) throw std::invalid_argument("Invalid address");
            return ip;
        };
        auto target = address(sample);
        auto local = address(source);
        auto best = [&](const SOCKADDR_INET* src) {
            MIB_IPFORWARD_ROW2 route{};
            SOCKADDR_INET chosen{};
            Check(GetBestRoute2(nullptr, 0, src, &target, 0, &route, &chosen));
            return route.InterfaceLuid.Value;
        };
        const auto initial = best(nullptr);
        if (initial == luid.Value) throw std::runtime_error("TUN already preferred");
        MIB_UNICASTIPADDRESS_ROW unicast{};
        InitializeUnicastIpAddressEntry(&unicast);
        unicast.InterfaceLuid = luid;
        unicast.Address = local;
        Check(GetUnicastIpAddressEntry(&unicast));
        unicast.SkipAsSource = TRUE;
        Check(SetUnicastIpAddressEntry(&unicast));

        targets.at(count) = target;
        original.at(count) = initial;
        auto& row = rows.at(count);
        InitializeIpForwardEntry(&row);
        row.InterfaceLuid = luid;
        row.DestinationPrefix.Prefix.si_family = family;
        row.DestinationPrefix.PrefixLength = 0;
        row.NextHop.si_family = family;
        row.Metric = 60000;
        row.Protocol = MIB_IPPROTO_NETMGMT;
        Check(CreateIpForwardEntry2(&row));
        ++count;
        if (best(nullptr) != initial || best(&local) != luid.Value)
            throw std::runtime_error("Could not isolate bound route");
    }
};

void Connect(UINT32 interfaceIndex, DWORD corePid, bool commit, bool suspendDnsFallback,
             bool selected = false, bool ipv6 = false) {
    NET_LUID luid{};
    Check(ConvertInterfaceIndexToLuid(interfaceIndex, &luid));
    BoundRoutes routes;
    if (selected) {
        routes.Add(luid, AF_INET, L"198.18.96.1", L"1.1.1.1");
        if (ipv6) routes.Add(luid, AF_INET6, L"fd73:796e:1::1", L"2606:4700:4700::1111");
    }
    Engine engine(true);
    Transaction txn(engine.handle);
    FWPM_FILTER_CONDITION0 condition{};
    condition.fieldKey = FWPM_CONDITION_IP_LOCAL_INTERFACE;
    condition.matchType = FWP_MATCH_EQUAL;
    condition.conditionValue.type = FWP_UINT64;
    condition.conditionValue.uint64 = &luid.Value;
    for (const auto& layer : Layers)
        Put(engine.handle, layer, true, 15, false, {condition});
    if (suspendDnsFallback) {
        // The live TUN rule wins; Windows uses adapter DNS only when the dynamic session disappears.
        SystemDns resolver;
        for (const auto& layer : Layers)
            for (const auto protocol : DnsProtocols)
                Put(engine.handle, layer, false, ConnectedDnsBlockWeight, false, resolver.Conditions(protocol));
    }
    if (!commit) return;
    HANDLE core = OpenProcess(SYNCHRONIZE, FALSE, corePid);
    if (!core) Check(GetLastError());
    if (selected) {
        // Do not ExitProcess on core death here. Unwind the WFP session and
        // remove our own routes on core exit, parent pipe closure or uplink loss.
        txn.Commit();
        std::cout << "OK" << std::endl;
        DWORD available = 0;
        while (WaitForSingleObject(core, 250) == WAIT_TIMEOUT &&
               PeekNamedPipe(GetStdHandle(STD_INPUT_HANDLE), nullptr, 0, nullptr, &available, nullptr) &&
               available == 0 && routes.StillIsolated()) {}
        CloseHandle(core);
        return;
    }
    HANDLE wait = nullptr;
    if (!RegisterWaitForSingleObject(&wait, core, CoreStopped, nullptr, INFINITE, WT_EXECUTEONLYONCE))
        Check(GetLastError());
    txn.Commit();
    std::cout << "OK" << std::endl;
    std::string ignored;
    std::getline(std::cin, ignored);
    UnregisterWaitEx(wait, INVALID_HANDLE_VALUE);
    CloseHandle(core);
}

void Disarm() {
    Engine engine;
    Transaction txn(engine.handle);
    MakeSubLayer(engine.handle);
    for (auto id : ExistingRules(engine.handle, true)) Check(FwpmFilterDeleteById0(engine.handle, id));
    txn.Commit();
}

void Release() {
    Engine engine;
    Transaction txn(engine.handle);
    for (auto id : ExistingRules(engine.handle)) Check(FwpmFilterDeleteById0(engine.handle, id));
    DWORD code = FwpmSubLayerDeleteByKey0(engine.handle, &SubLayer);
    if (code != FWP_E_SUBLAYER_NOT_FOUND) Check(code);
    txn.Commit();
}
}

int wmain(int argc, wchar_t** argv) {
    try {
        std::wstring action = argc > 1 ? argv[1] : L"";
        if ((action == L"arm" || action == L"validate") && argc >= 5) {
            Arm(argv[2], argv[3], argv[4], argc, argv, action == L"arm");
        } else if ((action == L"permit" || action == L"validate-permit") &&
                   (argc == 4 || (argc == 5 && std::wstring(argv[4]) == L"except-dns"))) {
            Connect(std::stoul(argv[2]), std::stoul(argv[3]), action == L"permit", argc == 5);
        } else if (action == L"permit-selected" && argc == 5 &&
                   (std::wstring(argv[4]) == L"4" || std::wstring(argv[4]) == L"46")) {
            Connect(std::stoul(argv[2]), std::stoul(argv[3]), true, false, true, std::wstring(argv[4]) == L"46");
        } else if (action == L"release" && argc == 2) {
            Release();
        } else if (action == L"disarm" && argc == 2) {
            Disarm();
        } else if (action == L"status" && argc == 2) {
            Engine engine;
            return IsArmed(engine.handle) ? 0 : 2;
        } else {
            throw std::invalid_argument("Unsupported guard command");
        }
        return 0;
    } catch (const WfpError& ex) {
        std::cerr << "Windows Filtering Platform: 0x" << std::hex << ex.code << std::endl;
    } catch (const std::exception& ex) {
        std::cerr << ex.what() << std::endl;
    }
    return 1;
}
