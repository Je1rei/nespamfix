package splittunnel

import (
	"net/netip"
	"testing"
)

func TestMappedPair(t *testing.T) {
	base := Addresses{
		TunnelIPv4: netip.MustParseAddr("192.0.2.4"), InternetIPv4: netip.MustParseAddr("198.18.96.1"),
		TunnelIPv6: netip.MustParseAddr("::ffff:192.0.2.4"), InternetIPv6: netip.MustParseAddr("::ffff:198.18.96.1"),
	}
	packet, err := encodeAddresses(base)
	if err != nil {
		t.Fatal(err)
	}
	got, err := decodeAddresses(packet)
	if err != nil || got != base {
		t.Fatalf("mapped endpoint mismatch: %+v, %v", got, err)
	}
	for _, invalid := range []string{"::", "::ffff:192.0.2.1", "2001:db8::1", "fe80::1"} {
		a := base
		a.InternetIPv6 = netip.MustParseAddr(invalid)
		if _, err := encodeAddresses(a); err == nil {
			t.Errorf("accepted mismatched alias %s", invalid)
		}
	}
	a := base
	a.TunnelIPv4 = netip.IPv4Unspecified()
	a.TunnelIPv6 = netip.MustParseAddr("::ffff:0.0.0.0")
	if _, err := encodeAddresses(a); err == nil {
		t.Fatal("accepted unspecified mapped source")
	}
}
