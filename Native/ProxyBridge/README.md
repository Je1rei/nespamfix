# ProxyBridge 4.4.0 for Nespamfix

Source https://github.com/InterceptSuite/ProxyBridge at 3e611b87a0aee2fcee79966b5c498d7b7c83fcc0 (MIT).
Apply retry-syn.patch from the repository root with git apply. Both address families retain the first TCP routing decision across SYN retransmissions with matching endpoints and initial sequence number for up to 90 seconds. A new connection on the same local port is classified again.

Build in Windows/src with the x64 MSVC 2022 developer prompt. Use the WinDivert 2.2.2 header and import library for the distributed x64 WinDivert.dll. The release build uses an import library generated from the named exports of that DLL with lib /machine:x64 /def:WinDivert.def /out:WinDivert.lib.

```cmd
cl /nologo /O2 /MT /GS /guard:cf /D_CRT_SECURE_NO_WARNINGS /D_WINSOCK_DEPRECATED_NO_WARNINGS /DPROXYBRIDGE_EXPORTS /DNDEBUG /LD ProxyBridge.c pb_util.c pb_process.c pb_rules.c pb_proxy.c pb_dns.c pb_socks5.c pb_http.c pb_conntrack.c pb_relay.c pb_udp.c pb_sockmap.c /link /Brepro /OPT:REF /OPT:ICF /DYNAMICBASE /NXCOMPAT WinDivert.lib ws2_32.lib iphlpapi.lib /OUT:ProxyBridgeCore.dll
```

Build-Candidate.ps1 and VpnAppRelay.cs pin the release DLL by SHA-256. Keep the original WinDivert.dll and WinDivert64.sys.
