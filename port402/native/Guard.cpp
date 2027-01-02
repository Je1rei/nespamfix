// Derived from Nespamfix 1.2.1.403. Lab-only WFP namespace, adapter and selected-app protection.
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
#include <map>
#include <set>
#include <fcntl.h>
#include <io.h>

#pragma comment(lib, "fwpuclnt.lib")
#pragma comment(lib, "iphlpapi.lib")
#pragma comment(lib, "advapi32.lib")
#pragma comment(lib, "ws2_32.lib")

namespace {
#ifdef NF_GUARD_FIXTURE
const GUID SubLayer = {0x9071aa74, 0x4a03, 0x42c7, {0xa8, 0x43, 0x3e, 0x90, 0x28, 0x1e, 0x6a, 0xed}};
#else
const GUID SubLayer = {0xc58263ce, 0x63a0, 0x4499, {0xab, 0xc3, 0x0d, 0x43, 0x58, 0x0e, 0x13, 0x06}};
#endif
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
        session.displayData.name = const_cast<wchar_t*>(L"Nespamfix Rust Lab");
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
    explicit Transaction(HANDLE handle, UINT32 flags = 0) : engine(handle) { Check(FwpmTransactionBegin0(engine, flags)); }
    ~Transaction() { if (!committed) FwpmTransactionAbort0(engine); }
#ifdef NF_GUARD_FIXTURE
    void Commit() = delete;
#else
    void Commit() { Check(FwpmTransactionCommit0(engine)); committed = true; }
#endif
};

void MakeSubLayer(HANDLE handle) {
    FWPM_SUBLAYER0 sub{};
    sub.subLayerKey = SubLayer;
    sub.displayData.name = const_cast<wchar_t*>(L"Nespamfix Rust Lab kill switch");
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
    filter.displayData.name = const_cast<wchar_t*>(allow ? L"Nespamfix Rust Lab allow" : L"Nespamfix Rust Lab block");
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

constexpr UINT8 ConnectedDnsBlockWeight = 13;
constexpr std::array<UINT8, 2> DnsProtocols = {IPPROTO_UDP, IPPROTO_TCP};

#include "GuardSelection.h"

#ifdef NF_GUARD_FIXTURE
}
#include "GuardFixture.h"
#else
void CALLBACK CoreStopped(void*, BOOLEAN) { ExitProcess(0); }

// Query the OS only. No packets or DNS requests are sent to these destinations.
std::string Uplink(ADDRESS_FAMILY family, const wchar_t* sample, NET_IFINDEX& index) {
    SOCKADDR_INET dest{}, source{};
    dest.si_family = family;
    auto bytes = [family](SOCKADDR_INET& ip) -> void* {
        return family == AF_INET ? static_cast<void*>(&ip.Ipv4.sin_addr)
                                 : static_cast<void*>(&ip.Ipv6.sin6_addr);
    };
    MIB_IPFORWARD_ROW2 route{};
    if (InetPtonW(family, sample, bytes(dest)) != 1 ||
        GetBestRoute2(nullptr, 0, nullptr, &dest, 0, &route, &source) != NO_ERROR ||
        (index && route.InterfaceIndex != index)) return {};
    MIB_IF_ROW2 row{};
    row.InterfaceLuid = route.InterfaceLuid;
    Check(GetIfEntry2(&row));
    if (row.OperStatus != IfOperStatusUp || row.Type == IF_TYPE_SOFTWARE_LOOPBACK ||
        row.Type == IF_TYPE_TUNNEL || std::wstring(row.Alias).starts_with(L"Nespamfix")) return {};
    char text[INET6_ADDRSTRLEN]{};
    if (!InetNtopA(family, bytes(source), text, sizeof(text))) return {};
    index = route.InterfaceIndex;
    return text;
}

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
    MIB_IF_ROW2 adapter{};
    adapter.InterfaceLuid = luid;
    Check(GetIfEntry2(&adapter));
    if (std::wstring(adapter.Alias) != L"Nespamfix Rust Lab")
        throw std::invalid_argument("Not our tunnel");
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

void EmptyLayer(bool create) {
    Engine engine;
    Transaction txn(engine.handle);
    RequireShape(ExistingRules(engine.handle).empty());
    if (create) MakeSubLayer(engine.handle);
    else {
        const auto status = FwpmSubLayerDeleteByKey0(engine.handle, &SubLayer);
        if (status != FWP_E_SUBLAYER_NOT_FOUND) Check(status);
    }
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
        if (action == L"identity" && argc == 2) {
            std::cout << "Rust402-c58263ce" << std::endl;
        } else if (action == L"uplink" && argc == 2) {
            NET_IFINDEX index = 0;
            const auto v4 = Uplink(AF_INET, L"1.1.1.1", index);
            if (v4.empty()) throw std::runtime_error("No IPv4 uplink");
            const auto v6 = Uplink(AF_INET6, L"2606:4700:4700::1111", index);
            std::cout << index << ' ' << v4 << ' ' << v6 << std::endl;
        } else if ((action == L"arm" || action == L"validate") && argc >= 6 && std::wstring(argv[2]) == L"only") {
            ArmSelected(argc, argv, action == L"arm");
        } else if ((action == L"permit" || action == L"validate-permit") &&
                   (argc == 4 || (argc == 5 && std::wstring(argv[4]) == L"except-dns"))) {
            Connect(std::stoul(argv[2]), std::stoul(argv[3]), action == L"permit", argc == 5);
        } else if (action == L"permit-selected" && argc == 5 &&
                   (std::wstring(argv[4]) == L"4" || std::wstring(argv[4]) == L"46")) {
            Connect(std::stoul(argv[2]), std::stoul(argv[3]), true, false, true, std::wstring(argv[4]) == L"46");
        } else if (action == L"release" && argc == 2) {
            Release();
        } else if (action == L"disarm" && argc == 2) {
            EmptyLayer(true);
        } else if (action == L"cleanup-empty" && argc == 2) {
            EmptyLayer(false);
        } else if (action == L"snapshot" && argc == 2) {
            Snapshot();
        } else if (action == L"release-if" && argc == 2) {
            ReleaseReviewed();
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
#endif
