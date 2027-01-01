package main

import (
	"bufio"
	"context"
	"encoding/json"
	"encoding/pem"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"net/url"
	"sync/atomic"
	"testing"
	"time"

	"github.com/metacubex/mihomo/component/ca"
	"github.com/metacubex/mihomo/log"
	"github.com/metacubex/mihomo/tunnel/statistic"
	"github.com/metacubex/quic-go"
	"github.com/metacubex/sing-quic/hysteria2"
	M "github.com/metacubex/sing/common/metadata"
	N "github.com/metacubex/sing/common/network"
	"github.com/metacubex/tls"
)

// The test server terminates the HEAD request locally. No DNS queries or
// external connections are needed to test actual QUIC auth and exit timing.
type testExit struct{ port atomic.Uint32 }

func (*testExit) NewPacketConnection(_ context.Context, c N.PacketConn, _ M.Metadata) error {
	return c.Close()
}
func (exit *testExit) NewConnection(_ context.Context, c net.Conn, m M.Metadata) error {
	defer c.Close()
	_ = c.SetDeadline(time.Now().Add(3 * time.Second))
	r, err := http.ReadRequest(bufio.NewReader(c))
	if err != nil {
		return err
	}
	if r.Method != "HEAD" || r.URL.Path != "/generate_204" {
		return fmt.Errorf("unexpected test request")
	}
	if (r.Host != "exit.test" && r.Host != "[2001:db8::1]") || m.Destination.String() != r.Host+":80" {
		return fmt.Errorf("unexpected test destination")
	}
	exit.port.Store(uint32(m.Source.Port))
	time.Sleep(5 * time.Millisecond)
	_, err = io.WriteString(c, "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
	return err
}

// Block just one direction on one established client socket. Independent
// handshakes from other ports must still reach the server.
type lossyHY2Socket struct {
	net.PacketConn
	dropDownlink atomic.Uint32
	dropUplink   atomic.Uint32
	dropped      atomic.Bool
	sentDownlink atomic.Bool
}

func (s *lossyHY2Socket) ReadFrom(b []byte) (int, net.Addr, error) {
	for {
		n, addr, err := s.PacketConn.ReadFrom(b)
		if err != nil || uint32(addr.(*net.UDPAddr).Port) != s.dropUplink.Load() {
			return n, addr, err
		}
		s.dropped.Store(true)
	}
}

func (s *lossyHY2Socket) WriteTo(b []byte, addr net.Addr) (int, error) {
	port := uint32(addr.(*net.UDPAddr).Port)
	if port == s.dropDownlink.Load() {
		return len(b), nil
	}
	n, err := s.PacketConn.WriteTo(b, addr)
	if err == nil && port == s.dropUplink.Load() && s.dropped.Load() {
		s.sentDownlink.Store(true)
	}
	return n, err
}

func TestCustomCertificateAndExit(t *testing.T) {
	fixture := httptest.NewTLSServer(nil)
	cert := fixture.TLS.Certificates[0]
	fixture.Close()
	localCA := pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: cert.Certificate[0]})
	socket, err := net.ListenPacket("udp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer socket.Close()
	network := &lossyHY2Socket{PacketConn: socket}
	exit := &testExit{}
	var rejectNew atomic.Bool
	var authenticated atomic.Uint32
	engine, err := hysteria2.NewService[int](hysteria2.ServiceOptions{
		Context: context.Background(), Logger: log.SingLogger, Handler: exit,
		// Send a server PING within the old-path probe window even when
		// the client can no longer reach us.
		QUICConfig: &quic.Config{KeepAlivePeriod: 200 * time.Millisecond},
		// Without bandwidth limits, the service calls this once after
		// authenticating a new session, never on a reused stream.
		SetBBRCongestion: func(*quic.Conn) { authenticated.Add(1) },
		TLSConfig: &tls.Config{
			Certificates: []tls.Certificate{{Certificate: cert.Certificate, PrivateKey: cert.PrivateKey}},
			GetConfigForClient: func(*tls.ClientHelloInfo) (*tls.Config, error) {
				if rejectNew.Load() {
					return nil, fmt.Errorf("new handshakes disabled for test")
				}
				return nil, nil
			},
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	const password = "local-🦊"
	engine.UpdateUsers([]int{1}, []string{password})
	if err = engine.Start(network); err != nil {
		t.Fatal(err)
	}
	defer engine.Close()
	ln, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	addr := ln.Addr().String()
	_ = ln.Close()
	secret := "local-integration-test"
	payload := map[string]any{
		"external-controller": addr, "secret": secret, "mode": "rule",
		"ipv6": true, "roxi-direct-ipv4-only": true,
		"proxies": []map[string]any{{"name": "HY2", "type": "hysteria2", "server": "127.0.0.1", "port": socket.LocalAddr().(*net.UDPAddr).Port, "password": password, "udp": true}},
		"rules":   []string{"MATCH,HY2"},
		"tls":     map[string]any{"custom-certifactes": []string{string(localCA)}},
	}
	client := http.Client{Transport: &http.Transport{}, Timeout: 10 * time.Second}
	call := func(method, path string, want int) map[string]any {
		t.Helper()
		req, _ := http.NewRequest(method, "http://"+addr+"/proxies/HY2"+path, nil)
		req.Header.Set("Authorization", "Bearer "+secret)
		r, err := client.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		defer r.Body.Close()
		if r.StatusCode != want {
			t.Fatalf("%s: got %d, expected %d", path, r.StatusCode, want)
		}
		var result map[string]any
		if want == 200 {
			if err = json.NewDecoder(r.Body).Decode(&result); err != nil {
				t.Fatal(err)
			}
		}
		return result
	}
	dir := t.TempDir()
	launch := func() {
		buf, err := json.Marshal(payload)
		if err != nil {
			t.Fatal(err)
		}
		if code := start(string(buf), dir, -1, nil); code != 0 {
			t.Fatalf("start %d", code)
		}
	}
	defer stop()
	launch()
	health := func(current, fresh, reconnected bool) {
		t.Helper()
		before := authenticated.Load()
		result := call("POST", "/health", 200)
		ms, ok := result["fresh_ms"].(float64)
		if result["current"] != current || result["fresh"] != fresh || result["reconnected"] != reconnected ||
			!ok || ms < 0 || ms > 10000 || float64(int(ms)) != ms {
			t.Fatalf("health = %v, want current=%t fresh=%t reconnected=%t", result, current, fresh, reconnected)
		}
		if got := authenticated.Load() - before; fresh && got != 1 || !fresh && got != 0 {
			t.Fatalf("fresh=%t, server authenticated %d new sessions", fresh, got)
		}
	}
	health(true, true, false)
	call("POST", "/handshake", 204)
	const target = "http://exit.test/generate_204"
	throughProxy := func() uint32 {
		t.Helper()
		exit.port.Store(0)
		value := call("GET", "/delay?url="+url.QueryEscape(target)+"&timeout=5000&expected=204", 200)
		if n, ok := value["delay"].(float64); !ok || n <= 0 || exit.port.Load() == 0 {
			t.Fatal("missing loopback exit response")
		}
		return exit.port.Load()
	}
	original := throughProxy()
	service.Lock()
	id := service.backupID
	service.Unlock()
	backup := backupRequest{Token: secret, Name: "HY2", Type: "hysteria2", UDP: true, Password: password,
		Server: "127.0.0.1", Port: socket.LocalAddr().(*net.UDPAddr).Port, CA: string(localCA)}
	newRequest := func(r backupRequest) string {
		t.Helper()
		id++
		r.ID = id
		buf, err := json.Marshal(r)
		if err != nil {
			t.Fatal(err)
		}
		return string(buf)
	}
	checkBackup := func(r backupRequest, want bool) {
		t.Helper()
		before := authenticated.Load()
		if probeBackup(newRequest(r)) != want {
			t.Fatalf("unexpected backup authentication, want %t", want)
		}
		if got := authenticated.Load() - before; want && got != 1 || !want && got != 0 {
			t.Fatalf("backup authenticated %d new sessions, want success=%t", got, want)
		}
	}
	untrusted := backup
	untrusted.CA = ""
	checkBackup(untrusted, false) // Must not inherit the active node's CA.
	checkBackup(backup, true)
	checkBackup(untrusted, false) // Must not retain the previous candidate's CA.
	wrong := backup
	wrong.Password = "incorrect"
	checkBackup(wrong, false)
	pinned := untrusted
	pinned.Fingerprint = ca.CalculateFingerprint(cert.Certificate[0])
	checkBackup(pinned, true)
	pinned.Fingerprint = ca.CalculateFingerprint([]byte("different certificate"))
	checkBackup(pinned, false)
	cancelled := newRequest(backup)
	cancelBackup(id)
	if probeBackup(cancelled) {
		t.Fatal("accepted a probe cancelled before dispatch")
	}
	blocked := func(cancel func()) {
		t.Helper()
		blackhole, err := net.ListenPacket("udp4", "127.0.0.1:0")
		if err != nil {
			t.Fatal(err)
		}
		defer blackhole.Close()
		candidate := backup
		candidate.Port = blackhole.LocalAddr().(*net.UDPAddr).Port
		request := newRequest(candidate)
		done := make(chan bool, 1)
		go func() { done <- probeBackup(request) }()
		_ = blackhole.SetReadDeadline(time.Now().Add(2 * time.Second))
		if _, _, err := blackhole.ReadFrom(make([]byte, 2048)); err != nil {
			t.Fatal("backup handshake never started")
		}
		cancelBackup(id - 1)
		select {
		case <-done:
			t.Fatal("old cancellation interrupted a newer backup")
		case <-time.After(20 * time.Millisecond):
		}
		cancel()
		select {
		case success := <-done:
			if success {
				t.Fatal("cancelled backup reported success")
			}
		case <-time.After(2 * time.Second):
			t.Fatal("backup authentication was not interrupted")
		}
	}
	blocked(func() { cancelBackup(id) })
	if throughProxy() != original {
		t.Fatal("testing backup nodes replaced the active session")
	}
	state := call("GET", "", 200)
	if !state["extra"].(map[string]any)[target].(map[string]any)["alive"].(bool) {
		t.Fatal("exit rejected 204")
	}
	// Only the direct exit is restricted. The loopback HY2 server must
	// still receive both domain names and literal IPv6 destinations.
	call("GET", "/delay?url="+url.QueryEscape("http://[2001:db8::1]/generate_204")+"&timeout=5000&expected=204", 200)
	health(true, true, false)
	if throughProxy() != original {
		t.Fatal("replaced a healthy session")
	}
	rejectNew.Store(true)
	health(true, false, false)
	if throughProxy() != original {
		t.Fatal("fresh handshake failure interrupted the working session")
	}
	network.dropDownlink.Store(original)
	health(false, false, false)
	rejectNew.Store(false)
	health(false, true, true)
	count := authenticated.Load()
	replacement := throughProxy()
	if replacement == original || authenticated.Load() != count {
		t.Fatal("exit did not reuse the independently authenticated replacement")
	}
	// A keepalive or retransmission from the server is unrelated to the
	// client's probe. It must not mask a failed uplink on the active socket.
	network.dropDownlink.Store(0)
	network.dropUplink.Store(replacement)
	health(false, true, true)
	if !network.dropped.Load() || !network.sentDownlink.Load() {
		t.Fatal("expected blocked uplink and unrelated downlink traffic on the old socket")
	}
	count = authenticated.Load()
	if throughProxy() == replacement || authenticated.Load() != count {
		t.Fatal("one-way failure did not switch traffic to the authenticated replacement")
	}
	network.dropUplink.Store(0)
	if up, down := statistic.DefaultManager.Total(); up != 0 || down != 0 {
		t.Fatal("probes counted as user traffic")
	}
	resetNetwork()
	call("POST", "/handshake", 204)
	blocked(pauseForReload)
	secret = "next-local-integration-test"
	payload["secret"] = secret
	delete(payload, "tls")
	launch()
	checkBackup(backup, false) // Token belongs to the retired session.
	backup.Token = secret
	checkBackup(backup, true)
	call("POST", "/handshake", 503)
}
