package route

import (
	"context"
	"crypto/x509"
	"encoding/json"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"net/netip"
	"strings"
	"sync/atomic"
	"syscall"
	"testing"
	"time"

	routertest "github.com/metacubex/http/httptest"
	"github.com/metacubex/mihomo/adapter/outbound"
	"github.com/metacubex/mihomo/component/resolver"
	"github.com/metacubex/mihomo/component/trie"
	C "github.com/metacubex/mihomo/constant"
	P "github.com/metacubex/mihomo/constant/provider"
	"github.com/metacubex/mihomo/rules/common"
	"github.com/metacubex/mihomo/tunnel"
	"github.com/metacubex/mihomo/tunnel/statistic"
)

type probeProxy struct {
	C.Proxy
	name string
}

func (p probeProxy) Name() string { return p.name }
func (p probeProxy) Type() C.AdapterType {
	if p.name == "DIRECT" {
		return C.Direct
	}
	return C.Hysteria2
}
func (probeProxy) Addr() string { return "gateway.example.com:443" }
func (p probeProxy) DialContext(_ context.Context, m *C.Metadata) (C.Conn, error) {
	if m.Type != C.INNER || m.Host != "" || m.DstIP.String() != "1.1.1.1" || m.DstPort != 443 {
		return nil, io.ErrUnexpectedEOF
	}
	if p.name == "DIRECT" {
		return nil, syscall.ECONNRESET
	}
	return nil, context.DeadlineExceeded
}

type probeProvider struct{ P.RuleProvider }

func (probeProvider) Count() int { return 1 }

type probeTracker struct {
	statistic.Tracker
	info *statistic.TrackerInfo
}

func (probeTracker) ID() string                     { return "test-id" }
func (p probeTracker) Info() *statistic.TrackerInfo { return p.info }

func TestRoxiProbeRequiresAnAuthorizedActiveConnection(t *testing.T) {
	p := probeTracker{info: &statistic.TrackerInfo{
		Metadata: &C.Metadata{Host: "example.com", Type: C.HTTPS, NetWork: C.TCP, DstPort: 443, Process: "browser.exe"},
		Start:    time.Now(), Rule: "Match", Chain: C.Chain{"HY2"},
	}}
	statistic.DefaultManager.Join(p)
	defer statistic.DefaultManager.Leave(p)
	const body = `{"connectionId":"test-id","host":"example.com","generation":42}`
	check := func(proxy, data string, status int) {
		t.Helper()
		r := routertest.NewRequest("POST", "/proxies/"+proxy+"/route-test", strings.NewReader(data))
		rec := routertest.NewRecorder()
		r = r.WithContext(context.WithValue(r.Context(), CtxKeyProxy, probeProxy{name: proxy}))
		checkRoxiTarget(rec, r)
		if rec.Code != status {
			t.Fatalf("%s %s got %d want %d", proxy, data, rec.Code, status)
		}
	}
	check("DIRECT", body, 400)
	check("HY2", `{"host":"example.com"}`, 400)
	check("HY2", strings.Replace(body, "test-id", "expired", 1), 409)
	check("HY2", strings.Replace(body, "example.com", "unrelated.com", 1), 409)
	check("HY2", body, 409)
}

// Exercise the actual controller path, grant and generation, without leaking a
// DNS lookup or connecting either adapter to the internet.
func TestRoxiProbeController(t *testing.T) {
	oldHosts := resolver.DefaultHosts
	resolver.DefaultHosts = resolver.NewHosts(trie.New[resolver.HostValue]())
	defer func() { resolver.DefaultHosts = oldHosts }()
	for host, ip := range map[string]string{"gateway.example.com": "9.9.9.9", "example.com": "1.1.1.1"} {
		if err := resolver.DefaultHosts.Insert(host, resolver.HostValue{IPs: []netip.Addr{netip.MustParseAddr(ip)}}); err != nil {
			t.Fatal(err)
		}
	}
	ps, provs := tunnel.UpdateProxies(map[string]C.Proxy{"HY2": probeProxy{name: "HY2"}, "DIRECT": probeProxy{name: "DIRECT"}}, nil)
	defer tunnel.UpdateProxies(ps, provs)
	rs, sub, sets := tunnel.UpdateRules([]C.Rule{common.NewMatch("HY2")}, nil, map[string]P.RuleProvider{"cn-domain": probeProvider{}, "cn-ip": probeProvider{}})
	defer tunnel.UpdateRules(rs, sub, sets)
	gen := tunnel.RoxiSnapshot().Generation + 1
	choice := tunnel.RoxiChoice{Host: "example.com", Process: "browser.exe", Mode: "observe"}
	if !tunnel.ApplyRoxiChoices(gen, []tunnel.RoxiChoice{choice}) {
		t.Fatal("grant rejected")
	}
	p := probeTracker{info: &statistic.TrackerInfo{
		Metadata: &C.Metadata{Host: choice.Host, ProcessPath: choice.Process, Type: C.HTTPS, NetWork: C.TCP, DstPort: 443},
		Start:    time.Now(), Rule: "Match", Chain: C.Chain{"HY2"},
	}}
	statistic.DefaultManager.Join(p)
	defer statistic.DefaultManager.Leave(p)
	raw, _ := json.Marshal(roxiProbeRequest{ConnectionID: p.ID(), Host: choice.Host, Generation: gen})
	check := func(status int) {
		t.Helper()
		rec := routertest.NewRecorder()
		proxyRouter().ServeHTTP(rec, routertest.NewRequest("POST", "/HY2/route-test", strings.NewReader(string(raw))))
		if rec.Code != status {
			t.Fatalf("got %d want %d", rec.Code, status)
		}
		if status == 200 {
			var result roxiProbeResponse
			if json.Unmarshal(rec.Body.Bytes(), &result) != nil || result.Generation != gen || result.Direct.Status != "reset" || result.HY2.Status != "timeout" {
				t.Fatalf("wrong pair %s", rec.Body.String())
			}
		}
	}
	check(200)
	// Both paths completed TLS, but the CDN changed the selected address.
	// Only this target's streak needs resetting. A stale generation is a
	// separate outcome, and must not be published as an outage either.
	grant, ok := tunnel.RoxiGrant(gen, p.info)
	if !ok {
		t.Fatal("probe grant")
	}
	pair := func() roxiProbeResponse {
		s := roxiProbeSample{Status: "ok", ElapsedMs: 24}
		return roxiProbeResponse{Generation: gen, Direct: s, HY2: s}
	}
	for i, ip := range []string{"1.1.1.1", "8.8.8.8", "8.8.8.8"} {
		resp := pair()
		if !resp.bind(p.info, grant, netip.MustParseAddr(ip)) {
			t.Fatal("valid pair rejected")
		}
		want := "ok"
		if i == 1 {
			want = "changed"
		}
		if resp.Direct.Status != want || resp.HY2.Status != want {
			t.Fatalf("address %s: %+v", ip, resp)
		}
	}
	// A fresh answer that is now protected skips the comparison. It must
	// not count as a failure of both paths for unrelated domains.
	resolver.DefaultHosts = resolver.NewHosts(trie.New[resolver.HostValue]())
	for host, ip := range map[string]string{"gateway.example.com": "9.9.9.9", choice.Host: "192.168.1.10"} {
		if err := resolver.DefaultHosts.Insert(host, resolver.HostValue{IPs: []netip.Addr{netip.MustParseAddr(ip)}}); err != nil {
			t.Fatal(err)
		}
	}
	check(409)
	if !tunnel.ApplyRoxiChoices(gen+1, nil) {
		t.Fatal("revoke failed")
	}
	stale := pair()
	if stale.bind(p.info, grant, netip.MustParseAddr("8.8.4.4")) {
		t.Fatal("stale generation published a changed address")
	}
	check(409)
}

func TestRoxiProbeRequest(t *testing.T) {
	good := `{"connectionId":"one","host":"example.com","generation":7}`
	body, ok := parseRoxiProbe(strings.NewReader(good))
	if !ok || body.Generation != 7 || body.Host != "example.com" || body.ConnectionID != "one" {
		t.Fatal("good input rejected")
	}
	for _, raw := range []string{
		`{}`, good + good, good + strings.Repeat(" ", 2048),
		strings.Replace(good, "7", "0", 1),
		strings.Replace(good, "7", `7,"url":"ignored"`, 1),
		strings.Replace(good, "7", `7,"port":80`, 1),
	} {
		if _, ok := parseRoxiProbe(strings.NewReader(raw)); ok {
			t.Error("accepted malformed body")
		}
	}
	m := &C.Metadata{NetWork: C.TCP, Type: C.HTTPS, Host: "EXAMPLE.com.", DstPort: 443}
	info := &statistic.TrackerInfo{Metadata: m, Rule: "Match", Chain: C.Chain{"HY2"}}
	if host, passive, ok := roxiProbeTarget(body.Host, info, "gateway.example.org"); !ok || passive || host != body.Host {
		t.Fatal("eligible target rejected")
	}
	for _, invalid := range []string{
		"127.0.0.1", "10.0.0.1", "169.254.169.254", "::1", "localhost", "a.local", "a.home.arpa", "a.lan", "foo.localhost", "http://example.com", "x@domain.com", "example.com:22", "example..org", "-x.org", "123.4", "gateway.example.org",
	} {
		m.Host = invalid
		if _, _, ok := roxiProbeTarget(invalid, info, "gateway.example.org"); ok {
			t.Errorf("accepted %q", invalid)
		}
	}
	m.Host = body.Host
	if _, _, ok := roxiProbeTarget("other.example.com", info, "gw"); ok {
		t.Error("ID is not bound to host")
	}
	for _, change := range []func(*statistic.TrackerInfo, *C.Metadata){
		func(i *statistic.TrackerInfo, m *C.Metadata) { i.Rule = "RuleSet" },
		func(i *statistic.TrackerInfo, m *C.Metadata) { i.Rule = "Domain" },
		func(i *statistic.TrackerInfo, m *C.Metadata) { i.Chain = C.Chain{"DIRECT"} },
		func(i *statistic.TrackerInfo, m *C.Metadata) { m.Type = C.INNER },
		func(i *statistic.TrackerInfo, m *C.Metadata) { m.DstPort = 8443 },
		func(i *statistic.TrackerInfo, m *C.Metadata) { m.NetWork = C.UDP },
		func(i *statistic.TrackerInfo, m *C.Metadata) { m.SniffHost = "hidden.example.com" },
		func(i *statistic.TrackerInfo, m *C.Metadata) { m.DstIP = netip.MustParseAddr("192.168.1.1") },
	} {
		copyMeta := *m
		item := &statistic.TrackerInfo{Metadata: &copyMeta, Rule: "Match", Chain: C.Chain{"HY2"}}
		change(item, &copyMeta)
		if _, _, ok := roxiProbeTarget(body.Host, item, "gw"); ok {
			t.Error("accepted ineligible tracker")
		}
	}
}

type passiveAdapter struct {
	probeProxy
	dials *atomic.Int32
}

func (passiveAdapter) Unwrap(*C.Metadata, bool) C.Proxy { return nil }
func (passiveAdapter) ProxyInfo() C.ProxyInfo           { return C.ProxyInfo{} }
func (p passiveAdapter) DialContext(_ context.Context, m *C.Metadata) (C.Conn, error) {
	p.dials.Add(1)
	if m.Type == C.INNER || p.name != "HY2" {
		return nil, io.ErrUnexpectedEOF
	}
	a, b := net.Pipe()
	go func() {
		defer b.Close()
		b.SetDeadline(time.Now().Add(time.Second))
		var one [1]byte
		if _, err := io.ReadFull(b, one[:]); err == nil {
			_, _ = b.Write(one[:])
		}
	}()
	return outbound.NewConn(a, p), nil
}

func TestRoxiPassiveProbeUsesOnlyMatchedConnection(t *testing.T) {
	oldHosts := resolver.DefaultHosts
	resolver.DefaultHosts = resolver.NewHosts(trie.New[resolver.HostValue]())
	defer func() { resolver.DefaultHosts = oldHosts }()
	for host, ip := range map[string]string{"gateway.example.com": "9.9.9.9", "cdn.example.org": "8.8.8.8"} {
		if err := resolver.DefaultHosts.Insert(host, resolver.HostValue{IPs: []netip.Addr{netip.MustParseAddr(ip)}}); err != nil {
			t.Fatal(err)
		}
	}
	var dials atomic.Int32
	ps, provs := tunnel.UpdateProxies(map[string]C.Proxy{
		"HY2":    passiveAdapter{probeProxy{name: "HY2"}, &dials},
		"DIRECT": passiveAdapter{probeProxy{name: "DIRECT"}, &dials},
	}, nil)
	defer tunnel.UpdateProxies(ps, provs)
	rs, sub, sets := tunnel.UpdateRules([]C.Rule{common.NewMatch("HY2")}, nil, map[string]P.RuleProvider{"cn-domain": probeProvider{}, "cn-ip": probeProvider{}})
	defer tunnel.UpdateRules(rs, sub, sets)
	defer map[tunnel.TunnelStatus]func(){tunnel.Running: tunnel.OnRunning, tunnel.Inner: tunnel.OnInnerLoading, tunnel.Suspend: tunnel.OnSuspend}[tunnel.Status()]()
	tunnel.OnRunning()
	for _, tc := range []struct {
		host, ip string
		port     uint16
		key      string
	}{
		{"", "8.8.8.8", 443, "8.8.8.8"},
		{"", "8.8.8.8", 8080, "8.8.8.8:8080"},
		{"", "2606:4700:4700::1111", 12345, "[2606:4700:4700::1111]:12345"},
		{"cdn.example.org", "", 80, "cdn.example.org:80"},
	} {
		gen := tunnel.RoxiSnapshot().Generation + 1
		if !tunnel.ApplyRoxiAutomatic(gen, nil) {
			t.Fatal("no epoch")
		}
		m := &C.Metadata{Host: tc.host, DstPort: tc.port, Process: "browser.exe", Type: C.HTTPS, NetWork: C.TCP}
		if tc.ip != "" {
			m.DstIP = netip.MustParseAddr(tc.ip)
		}
		a, b := net.Pipe()
		done := make(chan struct{})
		go func() { defer close(done); tunnel.Tunnel.HandleTCPConn(b, m) }()
		a.SetDeadline(time.Now().Add(3 * time.Second))
		if _, err := a.Write([]byte{7}); err != nil {
			t.Fatal(err)
		}
		if _, err := io.ReadAll(a); err != nil {
			t.Fatal(err)
		}
		a.Close()
		<-done
		if dials.Swap(0) != 1 {
			t.Fatal("expected a single application dial")
		}
		states := tunnel.RoxiSnapshot().States
		if len(states) != 1 || states[0].Host != tc.key || states[0].ConnectionID == "" {
			t.Fatalf("missing tracker for %s: %+v", tc.key, states)
		}
		check := func(host string, status int) {
			t.Helper()
			raw, _ := json.Marshal(roxiProbeRequest{Generation: gen, ConnectionID: states[0].ConnectionID, Host: host})
			rec := routertest.NewRecorder()
			proxyRouter().ServeHTTP(rec, routertest.NewRequest("POST", "/HY2/route-test", strings.NewReader(string(raw))))
			if rec.Code != status {
				t.Fatalf("target %s: got %d want %d", host, rec.Code, status)
			}
			if status == 200 {
				var resp roxiProbeResponse
				if json.Unmarshal(rec.Body.Bytes(), &resp) != nil || resp.Direct.Status != "passive" || resp.HY2.Status != "passive" {
					t.Fatalf("not a passive observation: %s", rec.Body.String())
				}
			}
		}
		check("8.8.8.8:9911", 409)
		check(tc.key, 200)
		check(tc.key, 409)
		if dials.Load() != 0 {
			t.Fatal("passive observation opened extra streams")
		}
	}
}

func TestRoxiProbeAddress(t *testing.T) {
	v4 := netip.MustParseAddr("1.1.1.1")
	v6 := netip.MustParseAddr("2606:4700:4700::1111")
	known := netip.Addr{}
	allow := func(ip netip.Addr) bool { return true }
	if target := roxiProbeAddress([]netip.Addr{v6, v4}, nil, known, allow); target != v4 {
		t.Fatal("unexpected address")
	}
	if target := roxiProbeAddress([]netip.Addr{v6, v4}, nil, v6, allow); target != v6 {
		t.Fatal("did not honor connected IP")
	}
	for _, bad := range []string{
		"0.1.2.3", "10.0.0.1", "100.64.0.9", "127.0.0.1", "169.254.169.254", "192.168.1.2", "192.0.2.1", "198.18.0.2",
		"198.19.0.4", "198.51.100.2", "203.0.113.1", "224.0.0.1", "240.0.0.1", "::", "::1", "::ffff:127.0.0.1",
		"fe80::4", "fdfe:dcba:9876::1", "64:ff9b::7f00:1", "2001:db8::1", "2002:7f00:1::1",
	} {
		if roxiProbeAddress([]netip.Addr{v4, netip.MustParseAddr(bad)}, nil, known, allow).IsValid() {
			t.Errorf("allowed mixed answer %s", bad)
		}
	}
	if roxiProbeAddress([]netip.Addr{v4}, []netip.Addr{v4}, known, allow).IsValid() {
		t.Fatal("node address allowed")
	}
	if roxiProbeAddress([]netip.Addr{v4}, nil, v6, allow).IsValid() {
		t.Fatal("changed address allowed")
	}
	if roxiProbeAddress([]netip.Addr{v4}, nil, known, func(ip netip.Addr) bool { return false }).IsValid() {
		t.Fatal("overrode matched IP rule")
	}
	defer tunnel.SetRoxiDirectIPv4Only(tunnel.RoxiDirectIPv4Only())
	tunnel.SetRoxiDirectIPv4Only(true)
	both := []netip.Addr{v6, v4}
	if roxiProbeAddress(both, nil, known, allow) != v4 {
		t.Error("lost IPv4 probe on mixed answer")
	}
	if roxiProbeAddress([]netip.Addr{v6}, nil, known, allow).IsValid() {
		t.Error("selected IPv6 probe without IPv6 uplink")
	}
	if roxiProbeAddress(both, nil, v6, allow).IsValid() {
		t.Error("probed or replaced the connected IPv6 address")
	}
	if roxiProbeAddress(both, []netip.Addr{v6}, known, allow).IsValid() ||
		roxiProbeAddress(both, nil, known, netip.Addr.Is4).IsValid() {
		t.Error("ignored IPv6 relay or rule conflict")
	}
}

func TestRoxiProbeTLS(t *testing.T) {
	// httptest's server certificate includes example.com. Both injected dials
	// use loopback only. Any HTTP request received would fail this test.
	var requests, opened atomic.Int32
	server := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { requests.Add(1) }))
	defer server.Close()
	roots := x509.NewCertPool()
	roots.AddCert(server.Certificate())
	ip := netip.MustParseAddr("1.1.1.1")
	dial := func(ctx context.Context, m *C.Metadata) (net.Conn, error) {
		if m.DstIP != ip || m.Host != "" || m.DstPort != 443 || m.NetWork != C.TCP || m.Type != C.INNER {
			t.Error("probe must dial the pinned IP on an internal stream")
		}
		opened.Add(1)
		return new(net.Dialer).DialContext(ctx, "tcp", server.Listener.Addr().String())
	}
	a, b := roxiProbeBoth(context.Background(), "example.com", ip, dial, dial, roots)
	if opened.Load() != 2 || a.Status != "ok" || b.Status != "ok" || a.ElapsedMs < 1 || b.ElapsedMs < 1 {
		t.Fatalf("missing paired result %+v %+v", a, b)
	}
	if got := roxiProbeTLS(context.Background(), "mismatch.example.org", ip, dial, roots); got.Status != "unknown" {
		t.Fatal("certificate error treated as usable evidence", got)
	}
	if requests.Load() != 0 {
		t.Fatal("application data sent")
	}
	noResponse := func(ctx context.Context, m *C.Metadata) (net.Conn, error) {
		c, other := net.Pipe()
		go func() { defer other.Close(); _, _ = io.Copy(io.Discard, other) }()
		return c, nil
	}
	ctx, stop := context.WithTimeout(context.Background(), 100*time.Millisecond)
	defer stop()
	if got := roxiProbeTLS(ctx, "example.com", ip, noResponse, roots); got.Status != "timeout" {
		t.Fatal("a stream alone is not a valid result", got)
	}
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	if got := roxiProbeTLS(ctx, "example.com", ip, dial, roots); got.Status != "unknown" || opened.Load() != 3 {
		t.Fatal("cancellation must not dial or record failure")
	}

	// Grant revoked while the stream is already open. No timeout sample
	// should leak into the next network's history.
	ctx, cancel = context.WithCancel(context.Background())
	ready := make(chan struct{})
	done := make(chan roxiProbeSample, 1)
	go func() {
		done <- roxiProbeTLS(ctx, "example.com", ip, func(ctx context.Context, m *C.Metadata) (net.Conn, error) {
			stream, e := noResponse(ctx, m)
			close(ready)
			return stream, e
		}, roots)
	}()
	<-ready
	cancel()
	select {
	case result := <-done:
		if result.Status != "unknown" {
			t.Fatalf("cancelled sample: %+v", result)
		}
	case <-time.After(time.Second):
		t.Fatal("cancellation did not interrupt TLS")
	}
}
