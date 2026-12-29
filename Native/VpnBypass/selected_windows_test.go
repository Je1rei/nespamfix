//go:build windows && amd64

package main

import (
	"net/netip"
	"testing"
)

func TestSplitAddresses(t *testing.T) {
	v4 := netip.MustParseAddr("192.0.2.4")
	v6 := netip.MustParseAddr("2001:db8::4")
	tun4 := netip.MustParseAddr("198.18.96.1")
	tun6 := netip.MustParseAddr("fd73:796e:1::1")
	ordinary := splitAddresses(v4, v6, false)
	if ordinary.InternetIPv4 != v4 || ordinary.InternetIPv6 != v6 ||
		ordinary.TunnelIPv4 != tun4 || ordinary.TunnelIPv6 != tun6 {
		t.Fatal("direct exclusions must still bind to the uplink")
	}
	selected := splitAddresses(v4, v6, true)
	if selected.InternetIPv4 != tun4 || selected.InternetIPv6 != tun6 ||
		selected.TunnelIPv4 != v4 || selected.TunnelIPv6 != v6 {
		t.Fatal("protected processes must bind to TUN")
	}
	single := splitAddresses(v4, netip.Addr{}, true)
	if !single.InternetIPv6.Is4In6() || !single.TunnelIPv6.Is4In6() ||
		single.InternetIPv6.Unmap() != tun4 || single.TunnelIPv6.Unmap() != v4 ||
		single.InternetIPv4 != tun4 || single.TunnelIPv4 != v4 {
		t.Fatal("dual-mode IPv4 connections must target the same private TUN address")
	}
	direct := splitAddresses(v4, netip.Addr{}, false)
	if direct.InternetIPv6.IsValid() || direct.TunnelIPv6 != tun6 || direct.InternetIPv4 != v4 {
		t.Fatal("the direct exclusion mode must not acquire IPv4-mapped aliases")
	}
}
