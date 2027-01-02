// Fixed public speed-test requests. The parent starts this process in a
// kill-on-close job and only then supplies the phase and the local SOCKS port.
package main

import (
	"bytes"
	"context"
	"crypto/tls"
	"errors"
	"fmt"
	"io"
	"mime"
	"net"
	"net/http"
	"net/http/httptrace"
	"net/url"
	"os"
	"strconv"
	"strings"
	"sync/atomic"
	"time"
)

const chunk = 4 << 20

func probe(phase string, port uint16) string {
	var target string
	method := http.MethodGet
	limit, upload := 8192, 0
	timeout := 4 * time.Second
	switch phase {
	case "Delay":
		target = "https://cp.cloudflare.com/generate_204"
	case "Gstatic":
		target = "https://www.gstatic.com/generate_204"
	case "Trace":
		target = "https://www.cloudflare.com/cdn-cgi/trace"
	case "Download":
		target = "https://speed.cloudflare.com/__down?bytes=" + strconv.Itoa(chunk)
		limit, timeout = chunk, 8*time.Second
	case "LibreDownload":
		target = "https://speed.fs-it.systems/backend/garbage.php?ckSize=1"
		limit, timeout = 1<<20, 6*time.Second
	case "Selectel":
		target = "https://speedtest.selectel.ru/100MB?nocache=" + strconv.FormatInt(time.Now().UnixMilli(), 10)
		limit, timeout = chunk, 8*time.Second
	case "Upload", "Sample", "Libre":
		target = "https://speed.cloudflare.com/__up"
		if phase == "Libre" {
			target = "https://speed.fs-it.systems/backend/empty.php"
		}
		method = http.MethodPost
		upload = 768 << 10
		if phase == "Sample" {
			upload = 128 << 10
		}
		timeout = 7 * time.Second
	default:
		return "ERR phase"
	}
	tr := &http.Transport{
		DialContext:        (&net.Dialer{Timeout: 4 * time.Second}).DialContext,
		DisableCompression: true, DisableKeepAlives: true, MaxResponseHeaderBytes: 32768,
		TLSHandshakeTimeout: 4 * time.Second, ForceAttemptHTTP2: true,
	}
	if port != 0 {
		tr.Proxy = http.ProxyURL(&url.URL{Scheme: "socks5h", Host: net.JoinHostPort("127.0.0.1", strconv.Itoa(int(port)))})
	}
	defer tr.CloseIdleConnections()
	client := &http.Client{Transport: tr, Timeout: timeout, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
	payload := bytes.NewReader(make([]byte, upload))
	req, err := http.NewRequestWithContext(context.Background(), method, target, payload)
	if err != nil {
		return "ERR request"
	}
	if upload > 0 {
		req.Header.Set("Content-Type", "application/octet-stream")
	}
	if phase == "Selectel" {
		req.Header.Set("Range", fmt.Sprintf("bytes=0-%d", chunk-1))
	}
	var ready time.Time
	var sent atomic.Bool
	req = req.WithContext(httptrace.WithClientTrace(req.Context(), &httptrace.ClientTrace{
		WroteRequest: func(info httptrace.WroteRequestInfo) { sent.Store(info.Err == nil) },
		GotConn:      func(httptrace.GotConnInfo) { ready = time.Now() },
	}))
	start := time.Now()
	res, err := client.Do(req)
	first := time.Since(start)
	if err != nil {
		var validation *tls.CertificateVerificationError
		var dns *net.DNSError
		var network net.Error
		switch {
		case errors.As(err, &validation):
			return "ERR tls"
		case errors.Is(err, context.DeadlineExceeded) || errors.As(err, &network) && network.Timeout():
			return "ERR timeout"
		case errors.As(err, &dns):
			return "ERR dns"
		default:
			return "ERR connection"
		}
	}
	defer res.Body.Close()
	if res.StatusCode < 200 || res.StatusCode >= 300 {
		return fmt.Sprintf("ERR HTTP%d", res.StatusCode)
	}
	if ready.IsZero() || upload != 0 && !sent.Load() {
		return "ERR partial"
	}
	typ, _, _ := mime.ParseMediaType(res.Header.Get("Content-Type"))
	if res.ContentLength > int64(limit) {
		return "ERR size"
	}
	count, err := io.Copy(io.Discard, io.LimitReader(res.Body, int64(limit)+1))
	elapsed := time.Since(start)
	if err != nil || count > int64(limit) || res.ContentLength >= 0 && count != res.ContentLength {
		return "ERR partial"
	}
	cr := res.Header.Get("Content-Range")
	if strings.ContainsAny(typ+cr, "|\r\n") || len(typ)+len(cr) > 140 {
		return "ERR headers"
	}
	return fmt.Sprintf("%d|%d|%d|%.9f|%.9f|%.9f|%s|%s", res.StatusCode, count, upload, first.Seconds(), ready.Sub(start).Seconds(), elapsed.Seconds(), typ, cr)
}

func main() {
	var phase string
	var port uint16
	if n, err := fmt.Fscan(io.LimitReader(os.Stdin, 64), &phase, &port); err != nil || n != 2 {
		return
	}
	fmt.Println(probe(phase, port))
}
