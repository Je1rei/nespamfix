# Windows native split routing

The helper uses the Microsoft-signed Mullvad split-tunnel driver package for ABI 1.3.0.0. The source revision is `0a0eb97f67d1dbcb3d08bda66d3b24f465d95475` and the binary revision is `5b6f46cde692acb77ee74b37b9fd3f1678c45a52`. See the [pinned package hashes](https://github.com/asciimoth/mullvad-split-tunnel-go/blob/v0.1.0/dev/winvm/native-driver-lock.json).

Build for Windows x64 with `go build -buildvcs=false -trimpath -o NespamfixBypass.exe .`. The app expects the executable in `Vpn` and the pinned INF, CAT and SYS in `Vpn/NativeSplitDriver`. The helper checks all three SHA-256 hashes, stages the signed package and demand-starts its own kernel service. It refuses to open an already loaded instance of the driver's shared device. Normal shutdown stops the driver and leaves the pinned package and stopped service available for reuse. An unexpectedly active Nespamfix driver service requires recovery before another session can use it.

The app prepares exclusions when the selected applications use the direct route and the kill switch is off. Sockets opened after preparation can stay on the physical interface across VPN start and stop. If a selected process or its child already has a UDP socket bound to all addresses, the app keeps the existing Xray direct route for that connection. The external port can change in this case. Windows' shared DNS client keeps its configured resolver.

The controller dependency and WFP sublayer code come from [mullvad-split-tunnel-go v0.1.0](https://github.com/asciimoth/mullvad-split-tunnel-go/tree/v0.1.0), which is licensed under GPL-3.0. The helper is also distributed under the project's GPL-3.0 license.
