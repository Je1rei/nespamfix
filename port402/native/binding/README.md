# Rust Lab selected application binding

Derived from Nespamfix 1.2.1.403 (eb6d4a1), Native/VpnBypass. The Go bridge
uses mullvad-split-tunnel-go v0.1.0 and the signed driver ABI 1.3.0.0.
Driver source revision 0a0eb97f67d1dbcb3d08bda66d3b24f465d95475,
binary revision 5b6f46cde692acb77ee74b37b9fd3f1678c45a52.
See the pinned driver digests in driver_windows.go and the MPL license
in the bundle. This controller is distributed under the project GPL-3.0 license.

Only the selected mode is accepted. A lab-specific service and driver image
isolate the installation. Keep the cross-client device mutex and free-device
check. Once READY-SELECTED is received, the Rust parent sends a JSON array
of absolute paths for each replacement, waits for UPDATED and closes stdin
to release the driver. New child processes inherit the parent binding.
The guard remains responsible for blocking physical access on loss of the
binding, independently of the lifetime of this helper.
