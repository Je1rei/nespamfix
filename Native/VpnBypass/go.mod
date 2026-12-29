module nespamfix/vpn-bypass

go 1.25.0

// Pinned v0.1.0 with the paired IPv4-mapped address check described in README.md.
replace github.com/asciimoth/mullvad-split-tunnel-go => ./third_party/mullvad-split-tunnel-go

require (
	github.com/asciimoth/mullvad-split-tunnel-go v0.1.0
	golang.org/x/sys v0.47.0
)
