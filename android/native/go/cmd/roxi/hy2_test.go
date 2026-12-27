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
	"testing"
	"time"

	"github.com/metacubex/mihomo/log"
	"github.com/metacubex/mihomo/tunnel/statistic"
	"github.com/metacubex/sing-quic/hysteria2"
	M "github.com/metacubex/sing/common/metadata"
	N "github.com/metacubex/sing/common/network"
	"github.com/metacubex/tls"
)

// The test server terminates the HEAD request locally. No DNS queries or
// external connections are needed to test actual QUIC auth and exit timing.
type testExit struct{}

func (testExit) NewPacketConnection(_ context.Context, c N.PacketConn, _ M.Metadata) error {
	return c.Close()
}
func (testExit) NewConnection(_ context.Context, c net.Conn, m M.Metadata) error {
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
	time.Sleep(5 * time.Millisecond)
	_, err = io.WriteString(c, "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
	return err
}

func TestCustomCertificateAndExit(t *testing.T) {
	fixture := httptest.NewTLSServer(nil)
	cert := fixture.TLS.Certificates[0]
	fixture.Close()
	ca := pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: cert.Certificate[0]})
	socket, err := net.ListenPacket("udp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer socket.Close()
	engine, err := hysteria2.NewService[int](hysteria2.ServiceOptions{
		Context: context.Background(), Logger: log.SingLogger, Handler: testExit{},
		TLSConfig: &tls.Config{Certificates: []tls.Certificate{{Certificate: cert.Certificate, PrivateKey: cert.PrivateKey}}},
	})
	if err != nil {
		t.Fatal(err)
	}
	const password = "local-🦊"
	engine.UpdateUsers([]int{1}, []string{password})
	if err = engine.Start(socket); err != nil {
		t.Fatal(err)
	}
	defer engine.Close()
	ln, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	addr := ln.Addr().String()
	_ = ln.Close()
	const secret = "local-integration-test"
	payload := map[string]any{
		"external-controller": addr, "secret": secret, "mode": "rule",
		"ipv6": true, "roxi-direct-ipv4-only": true,
		"proxies": []map[string]any{{"name": "HY2", "type": "hysteria2", "server": "127.0.0.1", "port": socket.LocalAddr().(*net.UDPAddr).Port, "password": password, "udp": true}},
		"rules":   []string{"MATCH,HY2"},
		"tls":     map[string]any{"custom-certifactes": []string{string(ca)}},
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
	call("POST", "/handshake", 204)
	const target = "http://exit.test/generate_204"
	value := call("GET", "/delay?url="+url.QueryEscape(target)+"&timeout=5000&expected=204", 200)
	if n, ok := value["delay"].(float64); !ok || n <= 0 {
		t.Fatal("empty delay result")
	}
	state := call("GET", "", 200)
	if !state["extra"].(map[string]any)[target].(map[string]any)["alive"].(bool) {
		t.Fatal("exit rejected 204")
	}
	// Only the direct exit is restricted. The loopback HY2 server must
	// still receive both domain names and literal IPv6 destinations.
	call("GET", "/delay?url="+url.QueryEscape("http://[2001:db8::1]/generate_204")+"&timeout=5000&expected=204", 200)
	if up, down := statistic.DefaultManager.Total(); up != 0 || down != 0 {
		t.Fatal("probes counted as user traffic")
	}
	resetNetwork()
	call("POST", "/handshake", 204)
	stop()
	delete(payload, "tls")
	launch()
	call("POST", "/handshake", 503)
}
