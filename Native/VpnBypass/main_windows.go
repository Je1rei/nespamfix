//go:build windows && amd64

package main

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"net/netip"
	"os"
	"runtime"
	"time"

	splittunnel "github.com/asciimoth/mullvad-split-tunnel-go"
	"golang.org/x/sys/windows"
)

var cleanupUnconfirmed = errors.New("direct-route cleanup was not confirmed")

func main() {
	if err := run(); err != nil {
		fmt.Fprintln(os.Stderr, err)
		if errors.Is(err, cleanupUnconfirmed) {
			os.Exit(2)
		}
		os.Exit(3)
	}
}

func run() (result error) {
	internet4 := flag.String("internet4", "", "Physical IPv4")
	internet6 := flag.String("internet6", "", "Physical IPv6, when available")
	selected := flag.Bool("selected", false, "Bind listed applications to the private TUN")
	flag.Parse()
	input4, err := netip.ParseAddr(*internet4)
	if err != nil || !input4.Is4() || flag.NArg() == 0 {
		return errors.New("physical IPv4 and excluded executable paths are required")
	}
	var input6 netip.Addr
	if *internet6 != "" {
		input6, err = netip.ParseAddr(*internet6)
		if err != nil || !input6.Is6() {
			return errors.New("invalid physical IPv6")
		}
	}

	// A mutex is owned by a Windows thread, not by the Go goroutine.
	runtime.LockOSThread()
	defer runtime.UnlockOSThread()
	mutexName, err := windows.UTF16PtrFromString("Global\\NespamfixVpnBypassSession")
	if err != nil {
		return err
	}
	mutex, err := windows.CreateMutex(nil, false, mutexName)
	if err != nil {
		return fmt.Errorf("open direct-route session mutex: %w", err)
	}
	defer windows.CloseHandle(mutex)
	wait, err := windows.WaitForSingleObject(mutex, 0)
	if err != nil {
		return fmt.Errorf("acquire direct-route session mutex: %w", err)
	}
	if wait != windows.WAIT_OBJECT_0 && wait != windows.WAIT_ABANDONED {
		return errors.New("another Nespamfix direct-route helper is active")
	}
	defer windows.ReleaseMutex(mutex)

	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	service, err := startOwnedDriver(ctx)
	if err != nil {
		return err
	}
	defer func() {
		if err := stopOwnedDriver(service); err != nil {
			result = errors.Join(result, cleanupUnconfirmed, err)
		}
	}()
	controller, err := splittunnel.Open()
	if err != nil {
		return err
	}
	defer func() {
		if err := controller.Close(); err != nil {
			result = errors.Join(result, cleanupUnconfirmed, err)
		}
	}()
	state, err := controller.State(ctx)
	if err != nil {
		return err
	}
	if state != splittunnel.StateStarted {
		return fmt.Errorf("driver already has a session: %s", state)
	}
	wfp, err := createWFPResources()
	if err != nil {
		return err
	}
	resetConfirmed := true
	defer func() {
		if err := wfp.close(resetConfirmed); err != nil {
			result = errors.Join(result, cleanupUnconfirmed, err)
		}
	}()
	layers, err := wfp.sublayers()
	if err != nil {
		return err
	}
	if err = controller.Initialize(ctx, layers); err != nil {
		return err
	}
	defer func() {
		cleanup, stop := context.WithTimeout(context.Background(), 15*time.Second)
		defer stop()
		if err := controller.Reset(cleanup); err != nil {
			resetConfirmed = false
			result = errors.Join(result, cleanupUnconfirmed, err)
		}
	}()
	snapshot, err := splittunnel.SnapshotProcesses()
	if err != nil {
		return err
	}
	if err = controller.RegisterProcesses(ctx, snapshot.Processes); err != nil {
		return err
	}
	addresses := splitAddresses(input4, input6, *selected)
	if err = controller.SetAddresses(ctx, addresses); err != nil {
		return err
	}
	if err = controller.SetExcludedPaths(ctx, flag.Args()); err != nil {
		return err
	}
	state, err = controller.State(ctx)
	if err != nil {
		return err
	}
	if state != splittunnel.StateEngaged {
		return fmt.Errorf("unexpected state %s", state)
	}
	if !*selected {
		fmt.Println("READY")
		_, _ = bufio.NewReader(os.Stdin).ReadByte()
		return nil
	}
	fmt.Println("READY-SELECTED")
	// The parent holds the operation lock and expands its block rules before
	// requesting a replacement. EOF is normal shutdown, never a wildcard.
	decoder := json.NewDecoder(os.Stdin)
	for {
		var paths []string
		if err := decoder.Decode(&paths); err != nil {
			if errors.Is(err, io.EOF) {
				return nil
			}
			return err
		}
		if len(paths) == 0 {
			return errors.New("empty protected selection")
		}
		update, done := context.WithTimeout(context.Background(), 5*time.Second)
		err := controller.SetExcludedPaths(update, paths)
		done()
		if err != nil {
			return err
		}
		fmt.Println("UPDATED")
	}
}

// The driver redirects listed processes from Tunnel to Internet. For protected
// processes the ordinary route is the forbidden side and TUN is the target.
func splitAddresses(v4, v6 netip.Addr, selected bool) splittunnel.Addresses {
	tun4 := netip.MustParseAddr("198.18.96.1")
	tun6 := netip.MustParseAddr("fd73:796e:1::1")
	if selected {
		if !v6.IsValid() {
			// Dual-mode sockets can reach the IPv6 WFP redirect layer even for
			// an IPv4 peer. Use the same endpoints in Winsock's mapped form.
			// These are driver aliases only. No IPv6 route is installed.
			v6 = netip.AddrFrom16(v4.As16())
			tun6 = netip.AddrFrom16(tun4.As16())
		}
		return splittunnel.Addresses{TunnelIPv4: v4, TunnelIPv6: v6, InternetIPv4: tun4, InternetIPv6: tun6}
	}
	return splittunnel.Addresses{TunnelIPv4: tun4, TunnelIPv6: tun6, InternetIPv4: v4, InternetIPv6: v6}
}
