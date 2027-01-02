//go:build windows && amd64

package main

import (
	"context"
	"crypto/sha256"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"syscall"
	"time"

	splittunnel "github.com/asciimoth/mullvad-split-tunnel-go"
	"golang.org/x/sys/windows"
	"golang.org/x/sys/windows/svc"
	"golang.org/x/sys/windows/svc/mgr"
)

const (
	driverService = "NespamfixRustLabBinding"
	driverLabel   = "Nespamfix Rust Lab Selected Routing"
	driverImage   = "NespamfixRustLabBinding-1.3.0.sys"
	driverSCMPath = "\\SystemRoot\\System32\\drivers\\" + driverImage
)

var driverFiles = []struct{ name, sha256 string }{
	{"mullvad-split-tunnel.inf", "3dd5905e5fb98d61a942a33e8c9a5ba07c3a2de1e4f319e1fec3e54df6591608"},
	{"mullvad-split-tunnel.cat", "c599926a0327d7ae06b534f4cd039db30392e1897bb9d03e4fec3631744a4e6d"},
	{"mullvad-split-tunnel.sys", "10cf25bbcfe51fd663a1fec88a98e9b858f3a579589bb2ec496b66e4fdd1b201"},
}

func openVerifiedDriverFile(path, digest string) (*os.File, error) {
	name, err := windows.UTF16PtrFromString(path)
	if err != nil {
		return nil, err
	}
	// Keep the verified bytes stable until pnputil or SCM has consumed them.
	handle, err := windows.CreateFile(name, windows.GENERIC_READ, windows.FILE_SHARE_READ,
		nil, windows.OPEN_EXISTING, windows.FILE_FLAG_OPEN_REPARSE_POINT, 0)
	if err != nil {
		return nil, err
	}
	var info windows.ByHandleFileInformation
	if err = windows.GetFileInformationByHandle(handle, &info); err != nil ||
		info.FileAttributes&(windows.FILE_ATTRIBUTE_REPARSE_POINT|windows.FILE_ATTRIBUTE_DIRECTORY) != 0 {
		windows.CloseHandle(handle)
		return nil, errors.Join(err, errors.New("unexpected driver file type"))
	}
	file := os.NewFile(uintptr(handle), path)
	sum := sha256.New()
	if _, err = io.Copy(sum, file); err == nil && fmt.Sprintf("%x", sum.Sum(nil)) != digest {
		err = errors.New("pinned SHA-256 mismatch")
	}
	if err == nil {
		_, err = file.Seek(0, io.SeekStart)
	}
	if err != nil {
		file.Close()
		return nil, err
	}
	return file, nil
}

func requireFreeDevice() error {
	controller, err := splittunnel.Open()
	if err == nil {
		controller.Close()
		return errors.New("the split tunnel device is already loaded by another session")
	}
	if !errors.Is(err, windows.ERROR_FILE_NOT_FOUND) && !errors.Is(err, windows.ERROR_PATH_NOT_FOUND) {
		return fmt.Errorf("cannot verify the split tunnel device is free: %w", err)
	}
	return nil
}

func copyDriverImage(systemPath string, source *os.File) error {
	existing, err := openVerifiedDriverFile(systemPath, driverFiles[2].sha256)
	if err == nil {
		return existing.Close()
	}
	if !errors.Is(err, windows.ERROR_FILE_NOT_FOUND) {
		return fmt.Errorf("check protected driver image: %w", err)
	}

	temp, err := os.CreateTemp(filepath.Dir(systemPath), driverImage+".tmp-")
	if err != nil {
		return err
	}
	defer os.Remove(temp.Name())
	_, copyErr := io.Copy(temp, source)
	err = errors.Join(copyErr, temp.Close())
	if err != nil {
		return err
	}
	from, _ := windows.UTF16PtrFromString(temp.Name())
	to, _ := windows.UTF16PtrFromString(systemPath)
	// A second service installer must never overwrite an existing image.
	return windows.MoveFileEx(from, to, windows.MOVEFILE_WRITE_THROUGH)
}

func startOwnedDriver(ctx context.Context) (*mgr.Service, error) {
	systemDirectory, err := windows.GetSystemDirectory()
	if err != nil {
		return nil, err
	}
	imagePath := filepath.Join(systemDirectory, "drivers", driverImage)
	scm, err := mgr.Connect()
	if err != nil {
		return nil, fmt.Errorf("open Service Control Manager: %w", err)
	}
	defer scm.Disconnect()

	service, err := scm.OpenService(driverService)
	newService := errors.Is(err, windows.ERROR_SERVICE_DOES_NOT_EXIST)
	if err != nil && !newService {
		return nil, fmt.Errorf("open the Nespamfix driver service: %w", err)
	}
	defer func() {
		// Ownership of the handle is transferred only after Start succeeds.
		if service != nil {
			service.Close()
		}
	}()
	if service != nil {
		config, err := service.Config()
		if err != nil {
			return nil, err
		}
		if config.ServiceType != windows.SERVICE_KERNEL_DRIVER ||
			config.StartType != mgr.StartManual || config.DisplayName != driverLabel ||
			!strings.EqualFold(config.BinaryPathName, driverSCMPath) {
			return nil, errors.New("the Nespamfix driver service name is already in use by another configuration")
		}
		status, err := service.Query()
		if err != nil || status.State != svc.Stopped {
			return nil, errors.Join(cleanupUnconfirmed, err, errors.New("the Nespamfix driver service is already active or cannot be checked"))
		}
	}
	if err = requireFreeDevice(); err != nil {
		return nil, err
	}

	executable, err := os.Executable()
	if err != nil {
		return nil, err
	}
	directory := filepath.Join(filepath.Dir(executable), "NativeSplitDriver")
	var packageFiles [3]*os.File
	for index, artifact := range driverFiles {
		file, err := openVerifiedDriverFile(filepath.Join(directory, artifact.name), artifact.sha256)
		if err != nil {
			return nil, fmt.Errorf("verify %s: %w", artifact.name, err)
		}
		packageFiles[index] = file
		defer file.Close()
	}
	if newService {
		stage := exec.CommandContext(ctx, filepath.Join(systemDirectory, "pnputil.exe"),
			"/add-driver", filepath.Join(directory, driverFiles[0].name))
		stage.SysProcAttr = &syscall.SysProcAttr{HideWindow: true}
		if err = stage.Run(); err != nil {
			return nil, fmt.Errorf("stage the signed driver catalog: %w", err)
		}
		if err = copyDriverImage(imagePath, packageFiles[2]); err != nil {
			return nil, fmt.Errorf("stage the protected driver image: %w", err)
		}
		service, err = scm.CreateService(driverService, driverSCMPath, mgr.Config{
			ServiceType: windows.SERVICE_KERNEL_DRIVER, StartType: mgr.StartManual,
			ErrorControl: mgr.ErrorNormal, DisplayName: driverLabel,
		})
		if err != nil {
			return nil, fmt.Errorf("create the Nespamfix driver service: %w", err)
		}
	}
	image, err := openVerifiedDriverFile(imagePath, driverFiles[2].sha256)
	if err != nil {
		return nil, fmt.Errorf("verify the protected driver image: %w", err)
	}
	defer image.Close()
	if err = requireFreeDevice(); err != nil {
		return nil, err
	}
	if err = ctx.Err(); err != nil {
		return nil, err
	}
	if err = service.Start(); err != nil {
		status, queryErr := service.Query()
		if queryErr != nil || status.State != svc.Stopped {
			return nil, errors.Join(cleanupUnconfirmed, err, queryErr)
		}
		return nil, fmt.Errorf("Windows did not load the signed Nespamfix driver: %w", err)
	}
	owned := service
	service = nil
	return owned, nil
}

func stopOwnedDriver(service *mgr.Service) (result error) {
	defer func() { result = errors.Join(result, service.Close()) }()
	if _, err := service.Control(svc.Stop); err != nil && !errors.Is(err, windows.ERROR_SERVICE_NOT_ACTIVE) {
		return fmt.Errorf("stop Nespamfix driver service: %w", err)
	}
	deadline := time.Now().Add(5 * time.Second)
	for {
		status, err := service.Query()
		if err != nil {
			return err
		}
		if status.State == svc.Stopped {
			return nil
		}
		if time.Now().After(deadline) {
			return errors.New("the Nespamfix driver service did not stop")
		}
		time.Sleep(100 * time.Millisecond)
	}
}
