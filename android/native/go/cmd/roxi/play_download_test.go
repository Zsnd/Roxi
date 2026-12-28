package main

import (
	"bufio"
	"encoding/json"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"net/netip"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	controllerTest "github.com/metacubex/http/httptest"
	"github.com/metacubex/mihomo/component/ca"
	"github.com/metacubex/mihomo/component/resolver"
	"github.com/metacubex/mihomo/component/trie"
	C "github.com/metacubex/mihomo/constant"
	P "github.com/metacubex/mihomo/constant/provider"
	"github.com/metacubex/mihomo/listener/inbound"
	"github.com/metacubex/mihomo/tunnel"
	"github.com/metacubex/mihomo/tunnel/statistic"
)

const (
	playAPI     = "services.googleapis.cn"
	playCDN     = "redirector.xn--ngstr-lra8j.com"
	domesticAPI = "api.bilibili.com"
)

// Terminate both test requests at a local HY2 server. No forwarding, DNS,
// external service, Android VPN device or real package is needed.
type playRelay struct{ C.Tunnel }

func (playRelay) HandleTCPConn(c net.Conn, _ *C.Metadata) {
	defer c.Close()
	_ = c.SetDeadline(time.Now().Add(5 * time.Second))
	req, err := http.ReadRequest(bufio.NewReader(c))
	if err != nil {
		return
	}
	defer req.Body.Close()
	var body string
	switch req.Host {
	case playAPI:
		body = playCDN
	case playCDN:
		body = "test-package"
	default:
		return
	}
	_, _ = fmt.Fprintf(c, "HTTP/1.1 200 OK\r\nContent-Length: %d\r\nConnection: close\r\n\r\n%s", len(body), body)
}

func playProviders(t *testing.T, home string) map[string]any {
	t.Helper()
	root := os.Getenv("ROXI_TEST_RULES")
	if root == "" {
		t.Skip("no bundled rules directory")
	}
	dir := filepath.Join(home, "rules", "builtin")
	if err := os.MkdirAll(dir, 0700); err != nil {
		t.Fatal(err)
	}
	providers := map[string]any{}
	for name, kind := range ruleFiles {
		file := name + ".mrs"
		buf, err := os.ReadFile(filepath.Join(root, file))
		if err != nil {
			t.Fatal(err)
		}
		path := filepath.Join(dir, file)
		if err := os.WriteFile(path, buf, 0600); err != nil {
			t.Fatal(err)
		}
		behavior := "domain"
		if kind == P.IPCIDR {
			behavior = "ipcidr"
		}
		providers[name] = map[string]any{"type": "file", "format": "mrs", "behavior": behavior, "path": path}
	}
	return providers
}

func startPlayRelay(t *testing.T) map[string]any {
	t.Helper()
	cert, key, pin, err := ca.NewRandomTLSKeyPair(ca.KeyPairTypeRSA)
	if err != nil {
		t.Fatal(err)
	}
	const password = "local-play-test"
	relay, err := inbound.NewHysteria2(&inbound.Hysteria2Option{
		BaseOption: inbound.BaseOption{NameStr: "play-test", Listen: "127.0.0.1", Port: "0"},
		Users:      map[string]string{"test": password}, Certificate: cert, PrivateKey: key,
	})
	if err != nil {
		t.Fatal(err)
	}
	if err := relay.Listen(playRelay{tunnel.Tunnel}); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = relay.Close() })
	addr, err := netip.ParseAddrPort(relay.Address())
	if err != nil || !addr.Addr().IsLoopback() {
		t.Fatal("nonlocal test relay")
	}
	return map[string]any{"type": "hysteria2", "name": "HY2", "server": addr.Addr().String(),
		"port": addr.Port(), "password": password, "fingerprint": pin, "udp": true}
}

func TestAndroidPlayDispatchAndDownload(t *testing.T) {
	home := t.TempDir()
	providers := playProviders(t, home)
	proxy := startPlayRelay(t)
	// Keep the production provider order. Omit the local-address bypass
	// because all three synthetic domains are pinned to the same loopback IP.
	lines := []string{
		"RULE-SET,google,HY2", "RULE-SET,cn-domain,DIRECT", "RULE-SET,microsoft-cn,DIRECT",
		"RULE-SET,apple-cn,DIRECT", "RULE-SET,gfw,HY2", "RULE-SET,openai,HY2",
		"RULE-SET,github,HY2", "RULE-SET,cn-ip,DIRECT,no-resolve", "MATCH,HY2",
	}
	var profile map[string]any
	if err := json.Unmarshal([]byte(directTestProfile(t)), &profile); err != nil {
		t.Fatal(err)
	}
	profile["mode"], profile["rule-providers"], profile["rules"] = "rule", providers, lines
	profile["proxies"] = []map[string]any{proxy}
	input, err := json.Marshal(profile)
	if err != nil {
		t.Fatal(err)
	}
	if code := start(string(input), home, -1, nil); code != 0 {
		t.Fatalf("start: %d", code)
	}
	defer stop()
	hosts := resolver.NewHosts(trie.New[resolver.HostValue]())
	for _, host := range []string{playAPI, playCDN, domesticAPI} {
		v, err := resolver.NewHostValue([]string{"127.0.0.1"})
		if err != nil || hosts.Insert(host, v) != nil {
			t.Fatal("cannot pin loopback target")
		}
	}
	previous := resolver.DefaultHosts
	resolver.DefaultHosts = hosts
	defer func() { resolver.DefaultHosts = previous }()
	direct := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, req *http.Request) {
		_, _ = io.WriteString(w, "direct-"+req.Host)
	}))
	defer direct.Close()
	port := uint16(direct.Listener.Addr().(*net.TCPAddr).Port)
	call := func(method, path, body string, out any) {
		t.Helper()
		req := controllerTest.NewRequest(method, path, strings.NewReader(body))
		req.Header.Set("Authorization", "Bearer "+profile["secret"].(string))
		w := controllerTest.NewRecorder()
		service.server.Handler.ServeHTTP(w, req)
		if w.Code != 200 || json.Unmarshal(w.Body.Bytes(), out) != nil {
			t.Fatalf("%s: %d %s", path, w.Code, w.Body)
		}
	}
	preview := func(host, exit, first string) tunnel.RoxiPreview {
		t.Helper()
		var result tunnel.RoxiPreview
		call("POST", "/proxies/HY2/rule-preview", fmt.Sprintf(`{"host":%q}`, host), &result)
		if result.Exit != exit || result.Adaptive || len(result.Matches) == 0 || result.Matches[0] != first {
			t.Fatalf("preview %s: %+v", host, result)
		}
		return result
	}
	p := preview(playAPI, "HY2", "RULE-SET,google,HY2")
	if len(p.Matches) < 2 || p.Matches[1] != "RULE-SET,cn-domain,DIRECT" {
		t.Fatalf("missing direct candidate: %+v", p)
	}
	preview(playCDN, "HY2", "RULE-SET,google,HY2")
	preview(domesticAPI, "DIRECT", "RULE-SET,cn-domain,DIRECT")
	if up, down := statistic.DefaultManager.Total(); up != 0 || down != 0 || len(statistic.DefaultManager.DrainRoxiClosed()) != 0 {
		t.Fatal("preview generated traffic")
	}
	read := func(host string) string {
		t.Helper()
		client, server := net.Pipe()
		defer client.Close()
		_ = client.SetDeadline(time.Now().Add(6 * time.Second))
		done := make(chan struct{})
		go func() {
			defer close(done)
			tunnel.Tunnel.HandleTCPConn(server, &C.Metadata{Type: C.TUN, NetWork: C.TCP, Host: host, DstPort: port})
		}()
		if _, err := fmt.Fprintf(client, "GET / HTTP/1.1\r\nHost: %s\r\nConnection: close\r\n\r\n", host); err != nil {
			t.Fatal(host, err)
		}
		resp, err := http.ReadResponse(bufio.NewReader(client), nil)
		if err != nil {
			t.Fatal(host, err)
		}
		data, err := io.ReadAll(resp.Body)
		_ = resp.Body.Close()
		_ = client.Close()
		if err != nil || resp.StatusCode != 200 {
			t.Fatal(host, resp.StatusCode, err)
		}
		select {
		case <-done:
		case <-time.After(3 * time.Second):
			t.Fatalf("connection not closed: %s", host)
		}
		return string(data)
	}
	download := read(playAPI)
	if download != playCDN || read(download) != "test-package" || read(domesticAPI) != "direct-"+domesticAPI {
		t.Fatal("unexpected dispatch, download or domestic response")
	}
	var records struct {
		Closed []struct {
			Metadata                   struct{ Host string }
			Chains                     []string
			Rule, RulePayload, Failure string
			Upload, Download           int64
		}
	}
	call("GET", "/connections?drain=true", "", &records)
	if len(records.Closed) != 3 {
		t.Fatalf("expected three completed connections: %+v", records)
	}
	for i, want := range []struct{ host, exit, payload string }{
		{domesticAPI, "DIRECT", "cn-domain"}, {playCDN, "HY2", "google"}, {playAPI, "HY2", "google"},
	} {
		got := records.Closed[i]
		if got.Metadata.Host != want.host || len(got.Chains) == 0 || got.Chains[0] != want.exit || got.Rule != "RuleSet" || got.RulePayload != want.payload || got.Failure != "" || got.Upload <= 0 || got.Download <= 0 {
			t.Fatalf("unexpected connection for %s: %+v", want.host, got)
		}
	}
	call("GET", "/connections?drain=true", "", &records)
	if records.Closed == nil || len(records.Closed) != 0 {
		t.Fatal("completed connections replayed")
	}
	override := "DOMAIN," + playAPI + ",DIRECT"
	next, err := json.Marshal(map[string]any{"rule-providers": providers, "rules": append([]string{override}, lines...)})
	if err != nil || !updateRules(string(next)) {
		t.Fatal("manual override rejected")
	}
	preview(playAPI, "DIRECT", override)
	if read(playAPI) != "direct-"+playAPI {
		t.Fatal("manual override failed to bypass the relay")
	}
	call("GET", "/connections?drain=true", "", &records)
	if len(records.Closed) != 1 {
		t.Fatalf("expected one manual override connection: %+v", records)
	}
	manual := records.Closed[0]
	if manual.Metadata.Host != playAPI || len(manual.Chains) == 0 || manual.Chains[0] != "DIRECT" ||
		manual.Rule != "Domain" || manual.RulePayload != playAPI || manual.Failure != "" {
		t.Fatalf("unexpected manual override record: %+v", manual)
	}
}
