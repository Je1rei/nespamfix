# Windows native split routing

The helper uses the Microsoft-signed Mullvad split-tunnel driver package for ABI 1.3.0.0. The source revision is `0a0eb97f67d1dbcb3d08bda66d3b24f465d95475` and the binary revision is `5b6f46cde692acb77ee74b37b9fd3f1678c45a52`. See the [pinned package hashes](https://github.com/asciimoth/mullvad-split-tunnel-go/blob/v0.1.0/dev/winvm/native-driver-lock.json).

Build for Windows x64 with `go build -buildvcs=false -trimpath -o NespamfixBypass.exe .`. The app expects the executable in `Vpn` and the pinned INF, CAT and SYS in `Vpn/NativeSplitDriver`. The helper checks all three SHA-256 hashes, stages the signed package and demand-starts its own kernel service. It refuses to open an already loaded instance of the driver's shared device. Normal shutdown stops the driver and leaves the pinned package and stopped service available for reuse. An unexpectedly active Nespamfix driver service requires recovery before another session can use it.

The app prepares exclusions when the selected applications use the direct route and the kill switch is off. Sockets opened after preparation can stay on the physical interface across VPN start and stop. If a selected process or its child already has a UDP socket bound to all addresses, the app keeps the existing Xray direct route for that connection. The external port can change in this case. Windows' shared DNS client keeps its configured resolver.

## Protected selection

OnlySelected with the kill switch uses a separate, session-only invocation with
`-selected`. The driver redirects listed processes from the physical address to
the private Wintun address. Windows still resolves shared DNS normally. VpnGuard
sets SkipAsSource and adds high-metric on-link routes for explicitly bound
sockets. It checks the preferred route before and after each addition and
closes its dynamic permit on a change of uplink. It does not install an IPv6
default route on an IPv4-only uplink. The persistent application blocks remain
independent of the helper. There is no fallback to full-device TUN or ProxyBridge.

The helper acknowledges startup with READY-SELECTED and accepts JSON arrays of
absolute executable paths on stdin. Each UPDATED reply confirms replacement of
the complete set. Close stdin to stop. The driver also inherits bindings for
new child processes. Xray blocks unrecognized owners and ignores direct exits
from subscriptions in this mode.

Windows can send an IPv4 connection from a dual-mode socket through the IPv6
redirect layer. On an IPv4-only uplink the selected-mode helper supplies
IPv4-mapped aliases for the same two IPv4 addresses. This does not assign an
IPv6 address to the physical NIC or add an IPv6 default route. Native dual-stack
uplinks and the direct-exclusion mode keep their original address handling.

The local module in third_party contains the runtime sources of v0.1.0.
The only change to its source is the paired-alias check in protocol.go.
Run `go test ./...` and `go test github.com/asciimoth/mullvad-split-tunnel-go`
from this directory. The VM-only test in Tools/SelectedVpnChecks exercises the
driver, local VLESS relay, protected and direct clients and Xray recovery.

The controller dependency and WFP sublayer code come from [mullvad-split-tunnel-go v0.1.0](https://github.com/asciimoth/mullvad-split-tunnel-go/tree/v0.1.0), which is licensed under GPL-3.0. The helper is also distributed under the project's GPL-3.0 license.
