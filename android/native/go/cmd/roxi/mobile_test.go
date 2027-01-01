package main

import (
	"encoding/json"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/netip"
	"os"
	"path/filepath"
	"strings"
	"sync/atomic"
	"syscall"
	"testing"
	"time"

	"github.com/metacubex/mihomo/component/dialer"
	"github.com/metacubex/mihomo/component/process"
	"github.com/metacubex/mihomo/component/resolver"
	C "github.com/metacubex/mihomo/constant"
	P "github.com/metacubex/mihomo/constant/provider"
	"github.com/metacubex/mihomo/listener"
	"github.com/metacubex/mihomo/tunnel"
	"github.com/metacubex/mihomo/tunnel/statistic"
)

func TestSessionConstraints(t *testing.T) {
	good := `{"external-controller":"127.0.0.1:44127","secret":"abcdefghijklmnop","tun":{"enable":true,"auto-route":true,"file-descriptor":53},"mixed-port":7890}`
	for _, bad := range []string{"", "null", "[]", strings.Replace(good, "127.0.0.1", "0.0.0.0", 1), strings.Replace(good, "44127", "0", 1), strings.Replace(good, "abcdefghijklmnop", "", 1)} {
		if _, err := parameters(bad, -1); err == nil {
			t.Fatal("accepted invalid control configuration")
		}
	}
	for _, value := range []string{`"false"`, "1", "null", "[]", "{}"} {
		if _, err := parameters(`{"roxi-direct-ipv4-only":`+value+","+good[1:], -1); err == nil {
			t.Errorf("accepted invalid direct IPv4 option %s", value)
		}
	}
	raw, err := parameters(good, -1)
	if err != nil || raw.Tun.Enable || raw.Tun.FileDescriptor != 0 || raw.AllowLan || raw.MixedPort != 0 {
		t.Fatal("unwanted takeover")
	}
	raw, err = parameters(good, 41)
	if err != nil || !raw.Tun.Enable || raw.Tun.FileDescriptor != 41 || raw.Tun.AutoRoute || raw.Tun.AutoDetectInterface {
		t.Fatal("fd not preserved")
	}
}

func TestApplicationUsesPreRewriteAddress(t *testing.T) {
	m := &C.Metadata{Type: C.TUN, NetWork: C.TCP, SrcIP: netip.MustParseAddr("198.18.0.1"), SrcPort: 12000, DstPort: 443, DstIP: netip.MustParseAddr("192.0.2.2"), RawDstAddr: &net.TCPAddr{IP: net.ParseIP("198.18.0.6"), Port: 443}}
	proto, src, dst := flow(m)
	if proto != 6 || src.String() != "198.18.0.1:12000" || dst.String() != "198.18.0.6:443" {
		t.Fatal("owner lookup lost the original endpoint")
	}
	m.NetWork = C.UDP
	m.RawDstAddr = &net.UDPAddr{IP: net.ParseIP("fdfe:dcba:9876::2"), Port: 53}
	proto, _, dst = flow(m)
	if proto != 17 || dst.String() != "[fdfe:dcba:9876::2]:53" {
		t.Fatal("IPv6 UDP tuple")
	}
}

type fakeApp struct {
	approved bool
	lastFD   int
	released int
}

func (a *fakeApp) protect(fd int) bool                                   { a.lastFD = fd; return a.approved }
func (a *fakeApp) release()                                              { a.released++ }
func (a *fakeApp) packageFor(int, netip.AddrPort, netip.AddrPort) string { return "dev.example.app" }

func TestProtectSockets(t *testing.T) {
	app := &fakeApp{}
	hooks.app = app
	defer func() { hooks.app = nil }()
	ln, err := net.ListenTCP("tcp4", &net.TCPAddr{IP: net.IPv4(127, 0, 0, 1)})
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	var raw syscall.RawConn
	if raw, err = ln.SyscallConn(); err != nil {
		t.Fatal(err)
	}
	if dialer.DefaultSocketHook("tcp4", "", raw) == nil || app.lastFD == 0 {
		t.Fatal("outbound allowed after protection was denied")
	}
	app.approved = true
	if err = dialer.DefaultSocketHook("udp4", "", raw); err != nil {
		t.Fatal(err)
	}
	ip := netip.MustParseAddr("198.18.0.1")
	name, err := process.FindPackageName(&C.Metadata{Type: C.TUN, NetWork: C.TCP, SrcIP: ip, DstIP: ip.Next(), SrcPort: 12000, DstPort: 443})
	if err != nil || name != "dev.example.app" {
		t.Fatal("app lookup failed")
	}
}

func directTestProfile(t *testing.T) string {
	t.Helper()
	ln, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	addr := ln.Addr().String()
	ln.Close()
	return `{"external-controller":"` + addr + `","secret":"local-test-secret","ipv6":true,
		"proxies":[{"name":"HY2","type":"hysteria2","server":"127.0.0.1","port":443,"password":"test"}],
		"rules":["MATCH,DIRECT"]}`
}

func TestDirectIPv6WithoutRoute(t *testing.T) {
	if code := start(directTestProfile(t), t.TempDir(), -1, nil); code != 0 {
		t.Fatalf("start: %d", code)
	}
	defer stop()
	original := dialer.DefaultSocketHook
	defer func() { dialer.DefaultSocketHook = original }()
	for _, tc := range []struct {
		ip   string
		mode C.DNSMode
		err  error
		want int
	}{
		{"2001:db8::1", C.DNSNormal, syscall.ENETUNREACH, 1},
		{"2001:db8::1", C.DNSNormal, syscall.ECONNRESET, 2},
		{"192.0.2.1", C.DNSNormal, syscall.ENETUNREACH, 2},
		{"2001:db8::1", C.DNSHosts, syscall.ENETUNREACH, 2},
	} {
		attempts := 0
		// Fail before any packet leaves the host. A terminal second error
		// bounds the test for failures that should still be retried.
		dialer.DefaultSocketHook = func(_, _ string, _ syscall.RawConn) error {
			attempts++
			if attempts == 1 {
				return tc.err
			}
			return resolver.ErrIPVersion
		}
		client, server := net.Pipe()
		client.Close()
		tunnel.Tunnel.HandleTCPConn(server, &C.Metadata{
			Type: C.TUN, NetWork: C.TCP, DNSMode: tc.mode, DstIP: netip.MustParseAddr(tc.ip), DstPort: 80,
		})
		if attempts != tc.want {
			t.Errorf("%s %v %v: dialed %d times, want %d", tc.ip, tc.mode, tc.err, attempts, tc.want)
		}
	}
}

type testDatagram struct{ done chan struct{} }

func (p testDatagram) LocalAddr() net.Addr                     { return &net.UDPAddr{IP: net.IPv6loopback, Port: 33221} }
func (p testDatagram) Data() []byte                            { return []byte{1} }
func (p testDatagram) Drop()                                   { close(p.done) }
func (p testDatagram) WriteBack([]byte, net.Addr) (int, error) { return 0, io.ErrClosedPipe }

func TestDirectIPv4OnlyReload(t *testing.T) {
	dir := t.TempDir()
	defer stop()
	original := dialer.DefaultSocketHook
	defer func() { dialer.DefaultSocketHook = original }()
	var attempts atomic.Int32
	dialer.DefaultSocketHook = func(_, _ string, _ syscall.RawConn) error {
		attempts.Add(1)
		return resolver.ErrIPVersion // no packets leave the test process
	}
	for i, tc := range []struct {
		option string
		want   int32
	}{{`"roxi-direct-ipv4-only":true,`, 0}, {`"roxi-direct-ipv4-only":false,`, 1}, {"", 1}} {
		profile := "{" + tc.option + directTestProfile(t)[1:]
		if code := start(profile, dir, -1, nil); code != 0 {
			t.Fatalf("start: %d", code)
		}
		if resolver.DisableIPv6 {
			t.Fatal("direct-only setting disabled global IPv6")
		}
		target := netip.MustParseAddr("2001:db8::1")
		client, server := net.Pipe()
		client.Close()
		tunnel.Tunnel.HandleTCPConn(server, &C.Metadata{Type: C.TUN, NetWork: C.TCP, DstIP: target, DstPort: 80})
		if n := attempts.Swap(0); n != tc.want {
			t.Errorf("session %d: %d TCP socket attempts, want %d", i, n, tc.want)
		}
		p := testDatagram{make(chan struct{})}
		tunnel.Tunnel.HandleUDPPacket(p, &C.Metadata{Type: C.TUN, NetWork: C.UDP, DstIP: target, DstPort: uint16(443 + i)})
		select {
		case <-p.done:
		case <-time.After(2 * time.Second):
			t.Fatal("UDP packet not released")
		}
		if n := attempts.Swap(0); n != tc.want {
			t.Errorf("session %d: %d UDP socket attempts, want %d", i, n, tc.want)
		}
		pauseForReload()
		if tunnel.RoxiDirectIPv4Only() {
			t.Fatal("paused session retained direct IPv4 restriction")
		}
	}
}

func TestEmbeddedLifetime(t *testing.T) {
	dir := filepath.Join(t.TempDir(), "Roxi")
	t.Cleanup(stop)
	listen, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	addr := listen.Addr().String()
	listen.Close()
	const secret = "abcdefghijklmnop"
	providers := map[string]map[string]any{}
	rules := []string{"IP-CIDR6,fe80::/10,DIRECT,no-resolve", "DOMAIN-WILDCARD,*.example.com,DIRECT", "PROCESS-NAME,dev.example.app,HY2"}
	if root := os.Getenv("ROXI_TEST_RULES"); root != "" {
		snapshot := filepath.Join(dir, "rules", "builtin")
		if err := os.MkdirAll(snapshot, 0700); err != nil {
			t.Fatal(err)
		}
		for name, kind := range ruleFiles {
			file := name + ".mrs"
			buf, err := os.ReadFile(filepath.Join(root, file))
			if err != nil {
				t.Fatal(err)
			}
			path := filepath.Join(snapshot, file)
			if err := os.WriteFile(path, buf, 0600); err != nil {
				t.Fatal(err)
			}
			behavior := "domain"
			if kind == P.IPCIDR {
				behavior = "ipcidr"
			}
			providers[name] = map[string]any{"type": "file", "format": "mrs", "behavior": behavior, "path": path}
			rules = append(rules, "RULE-SET,"+name+",DIRECT")
		}
		if validProviders(providers, t.TempDir()) {
			t.Fatal("accepted rules from another home")
		}
	}
	physical := []string{"192.0.2.1", "[2001:db8::1]:53"}
	payload, err := json.Marshal(map[string]any{
		"profile": map[string]bool{"store-selected": false, "store-fake-ip": false}, "external-controller": addr, "secret": secret, "mode": "rule",
		"ipv6": true, "find-process-mode": "always",
		"dns": map[string]any{"enable": true, "ipv6": true, "enhanced-mode": "fake-ip", "nameserver": []string{"https://1.1.1.1/dns-query#HY2"},
			"fake-ip-range": "198.18.0.1/16", "fake-ip-range6": "fdfe:dcba:9876::1/64",
			"default-nameserver": physical, "direct-nameserver": physical, "proxy-server-nameserver": physical,
			"nameserver-policy": map[string]any{"+.lan": physical},
		},
		"tun":            map[string]any{"enable": true, "stack": "gvisor", "mtu": 1500, "inet6-address": []string{"fdfe:dcba:9876::1/126"}, "dns-hijack": []string{"any:53", "tcp://any:53"}},
		"proxies":        []map[string]any{{"name": "HY2", "type": "hysteria2", "server": "127.0.0.1", "port": 443, "password": "测试🦊", "udp": true}},
		"rule-providers": providers, "rules": append(rules, "MATCH,HY2"),
	})
	if err != nil {
		t.Fatal(err)
	}
	client := &http.Client{Transport: &http.Transport{}, Timeout: time.Second * 2}
	for i := 0; i < 3; i++ {
		app := &fakeApp{}
		if code := start(string(payload), dir, -1, app); code != 0 {
			t.Fatalf("start %d", code)
		}
		if err := protectSocket("", "", nil); err != nil {
			t.Fatal("self-test requires VPN protection")
		}
		second := &fakeApp{}
		if start(string(payload), dir, -1, second) != 1 || second.released != 1 {
			t.Fatal("duplicate start displaced the owner")
		}
		if listener.GetTunConf().Enable {
			t.Fatal("unexpected TUN")
		}
		for _, row := range []struct {
			method, path string
			token        bool
			want         int
		}{
			{"GET", "/version", true, 200}, {"GET", "/configs", true, 200}, {"GET", "/proxies/HY2", true, 200},
			{"GET", "/connections", false, 401}, {"GET", "/connections", true, 200},
			{"GET", "/connections?drain=true", false, 401}, {"GET", "/connections?drain=true", true, 200},
			{"GET", "/dns/query?name=www.google.com&type=A", false, 401},
			{"GET", "/dns/query?name=example.test&type=A", true, 404},
			{"GET", "/dns/query?name=www.google.com&type=AAAA", true, 404},
			{"POST", "/proxies/HY2/rule-preview", false, 401}, {"POST", "/proxies/HY2/rule-preview", true, 400},
			{"GET", "/proxies/HY2/route-observations", true, 200}, {"GET", "/restart", true, 404}, {"GET", "/storage", true, 404},
			{"GET", "/proxies/DIRECT", true, 404}, {"GET", "/proxies/HY2/delay", true, 400},
			{"PUT", "/proxies/HY2/route-choices", true, 400}, {"POST", "/proxies/HY2/route-test", true, 400},
			{"POST", "/proxies/HY2/handshake", false, 401}, {"POST", "/proxies/HY2/health", false, 401},
			{"POST", "/proxies/DIRECT/health", true, 404}, {"GET", "/proxies/HY2/health", true, 405},
			{"POST", "/proxies/HY2/health?force=true", true, 400},
			{"PUT", "/configs", true, 405},
		} {
			req, _ := http.NewRequest(row.method, "http://"+addr+row.path, nil)
			if row.token {
				req.Header.Set("Authorization", "Bearer "+secret)
			}
			r, err := client.Do(req)
			if err != nil {
				t.Fatal(err)
			}
			data, err := io.ReadAll(r.Body)
			r.Body.Close()
			if err != nil {
				t.Fatal(err)
			}
			if r.StatusCode != row.want {
				t.Fatalf("%s %s: %d", row.method, row.path, r.StatusCode)
			}
			if row.path == "/connections" && row.token {
				var value map[string]any
				if err := json.Unmarshal(data, &value); err != nil {
					t.Fatal(err)
				}
				for _, key := range []string{"proxyUploadTotal", "proxyDownloadTotal", "directUploadTotal", "directDownloadTotal", "uploadTotal", "downloadTotal"} {
					if value[key] != float64(0) {
						t.Fatalf("missing or nonzero %s", key)
					}
				}
			}
		}
		if len(providers) > 0 {
			current := tunnel.RoxiSnapshot().Generation + 1
			choices := func(gen uint64, want int) {
				body := fmt.Sprintf(`{"generation":%d,"automatic":true,"choices":[]}`, gen)
				req, _ := http.NewRequest("PUT", "http://"+addr+"/proxies/HY2/route-choices", strings.NewReader(body))
				req.Header.Set("Authorization", "Bearer "+secret)
				r, err := client.Do(req)
				if err != nil {
					t.Fatal(err)
				}
				r.Body.Close()
				if r.StatusCode != want {
					t.Fatalf("generation %d: %d", gen, r.StatusCode)
				}
			}
			choices(current, 204)
			suspendAdaptive()
			choices(current, 409)
			choices(current+1, 204)
			t.Run("adaptiveStep", checkMobileAdaptiveStep)
		}
		statistic.DefaultManager.PushUploaded(42)
		resetNetwork()
		if up, _ := statistic.DefaultManager.Total(); up != 42 {
			t.Fatal("reset lost traffic")
		}
		if i == 0 {
			for _, pool := range service.pools {
				if pool == nil {
					t.Fatal("missing dual-stack fake-IP pool")
				}
				pool.Lookup("before.example")
			}
			old := service.pools
			pauseForReload()
			if app.released != 1 || service.listener != nil {
				t.Fatal("pause kept live resources")
			}
			app = &fakeApp{}
			if code := start(string(payload), dir, -1, app); code != 0 {
				t.Fatalf("reload %d", code)
			}
			for j, pool := range service.pools {
				ip := old[j].Lookup("before.example")
				if pool.Lookup("another.example") == ip {
					t.Fatal("reassigned active fake address")
				}
				if host, ok := pool.LookBack(ip); !ok || host != "before.example" {
					t.Fatal("lost fake address on reload")
				}
			}
		}
		stop()
		stop()
		if service.pools[0] != nil || service.pools[1] != nil {
			t.Fatal("stop retained DNS mapping")
		}
		if app.released != 1 {
			t.Fatal("callback reference leak")
		}
		l, err := net.Listen("tcp4", addr)
		if err != nil {
			t.Fatal("controller still bound")
		}
		l.Close()
	}
}
