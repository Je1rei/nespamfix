//go:build windows && amd64

package main

import (
	"bufio"
	"context"
	"errors"
	"flag"
	"fmt"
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
	if err = controller.SetAddresses(ctx, splittunnel.Addresses{
		TunnelIPv4:   netip.MustParseAddr("198.18.96.1"),
		TunnelIPv6:   netip.MustParseAddr("fd73:796e:1::1"),
		InternetIPv4: input4, InternetIPv6: input6,
	}); err != nil {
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
	fmt.Println("READY")
	_, _ = bufio.NewReader(os.Stdin).ReadByte()
	return nil
}
