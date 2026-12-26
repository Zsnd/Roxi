package tunnel

import (
	"context"
	"fmt"
	"io"
	"net"
	"net/netip"
	"testing"
	"time"

	N "github.com/metacubex/mihomo/common/net"
	"github.com/metacubex/mihomo/component/resolver"
	"github.com/metacubex/mihomo/component/trie"
	C "github.com/metacubex/mihomo/constant"
	P "github.com/metacubex/mihomo/constant/provider"
	"github.com/metacubex/mihomo/rules/common"
	"github.com/metacubex/mihomo/tunnel/statistic"
)

type flowProxy struct {
	C.Proxy
	name string
	kind C.AdapterType
}

func (p flowProxy) Name() string                     { return p.name }
func (p flowProxy) Type() C.AdapterType              { return p.kind }
func (p flowProxy) Addr() string                     { return "node.domain.net:443" }
func (p flowProxy) SupportUDP() bool                 { return true }
func (p flowProxy) Unwrap(*C.Metadata, bool) C.Proxy { return nil }

type flowRemoteRule struct {
	C.Rule
	name string
}

func (f flowRemoteRule) RuleType() C.RuleType { return C.RuleSet }
func (f flowRemoteRule) Payload() string      { return f.name }

type flowProvider struct{ P.RuleProvider }

func (flowProvider) Count() int { return 1 }

func flowSetup(t *testing.T, kind string) (*C.Metadata, RoxiChoice, uint64) {
	t.Helper()
	priorProxies, priorProviders := UpdateProxies(map[string]C.Proxy{"DIRECT": flowProxy{name: "DIRECT", kind: C.Direct}, "HY2": flowProxy{name: "HY2", kind: C.Hysteria2}}, nil)
	oldRules, oldSubs, oldSets := UpdateRules([]C.Rule{common.NewMatch("HY2")}, nil, map[string]P.RuleProvider{"cn-domain": flowProvider{}, "cn-ip": flowProvider{}})
	t.Cleanup(func() { UpdateRules(oldRules, oldSubs, oldSets); UpdateProxies(priorProxies, priorProviders) })
	entry := RoxiChoice{Host: "download.example.com", Process: "browser.exe", Mode: kind, TrialID: 9, TTLSecs: 500}
	gen := RoxiSnapshot().Generation + 1
	if !ApplyRoxiChoices(gen, []RoxiChoice{entry}) {
		t.Fatal("apply failed")
	}
	m := &C.Metadata{Host: entry.Host, ProcessPath: entry.Process, NetWork: C.TCP, DstPort: 443}
	if kind != "observe" {
		flowPin(t, m, gen)
	}
	return m, entry, gen
}

func flowPin(t *testing.T, m *C.Metadata, g uint64) {
	t.Helper()
	info := &statistic.TrackerInfo{Start: time.Now(), Metadata: m, Rule: "Match", Chain: C.Chain{"HY2"}}
	grant, ok := RoxiGrant(g, info)
	if !ok || !BindRoxiProbe(g, info, grant, netip.MustParseAddr("8.8.8.8")) {
		t.Fatal("pin failed")
	}
}

func setupFlowDNS(t *testing.T, host, answer, node string) {
	t.Helper()
	prev := resolver.DefaultHosts
	t.Cleanup(func() { resolver.DefaultHosts = prev })
	resolver.DefaultHosts = resolver.NewHosts(trie.New[resolver.HostValue]())
	for name, ip := range map[string]string{host: answer, "node.domain.net": node} {
		v, err := resolver.NewHostValue([]string{ip})
		if err != nil || resolver.DefaultHosts.Insert(name, v) != nil {
			t.Fatal("test DNS")
		}
	}
}

func flowMatch(t *testing.T, m *C.Metadata, expected string) *roxiFlow {
	t.Helper()
	p, r, err := match(m, C.RuleMatchHelper{})
	if err != nil || p.Name() != expected {
		t.Fatalf("unexpected choice %s, %v", p.Name(), err)
	}
	flow, _ := r.(*roxiFlow)
	if (r.Payload() == "roxi-adaptive") != (flow != nil && expected == "DIRECT") {
		t.Fatal("incorrect payload")
	}
	return flow
}

func TestRoxiChoiceScope(t *testing.T) {
	m, c, gen := flowSetup(t, "direct")
	if flowMatch(t, m, "DIRECT") == nil {
		t.Fatal("missing flow")
	}
	for _, edit := range []func(*C.Metadata){
		func(mm *C.Metadata) { mm.NetWork = C.UDP }, func(mm *C.Metadata) { mm.Type = C.INNER }, func(mm *C.Metadata) { mm.DstPort = 80 },
		func(mm *C.Metadata) { mm.ProcessPath = "other.exe" }, func(mm *C.Metadata) { mm.Host = "cdn." + c.Host }, func(mm *C.Metadata) { mm.DstIP = netip.MustParseAddr("10.0.0.3") },
		func(mm *C.Metadata) { mm.DstIP = netip.MustParseAddr("2606:4700:4700::1111") },
	} {
		mm := m.Clone()
		edit(mm)
		f := flowMatch(t, mm, "HY2")
		if f != nil && !mm.DstIP.IsValid() {
			t.Fatal("unexpected observation")
		}
	}
	original := rules
	for _, early := range []C.Rule{common.NewDomain(c.Host, "DIRECT"), common.NewDomain(c.Host, "HY2"), flowRemoteRule{common.NewDomain(c.Host, "HY2"), "gfw"}, flowRemoteRule{common.NewDomain(c.Host, "DIRECT"), "cn-domain"}} {
		rules = append([]C.Rule{early}, original...)
		if flowMatch(t, m, early.Adapter()) != nil {
			t.Fatal("chosen before fixed rule")
		}
	}
	rules = original
	UpdateRules(original, nil, nil)
	if ApplyRoxiChoices(gen, []RoxiChoice{c}) || ApplyRoxiChoices(gen+1, []RoxiChoice{c}) {
		t.Fatal("enabled in global config")
	}
	if flowMatch(t, m, "HY2") != nil {
		t.Fatal("global config observed")
	}
}

func TestRoxiChoiceBudgetAndExpiry(t *testing.T) {
	m, c, g := flowSetup(t, "trial")
	for n := 2; n >= 0; n-- {
		first := flowMatch(t, m, "DIRECT")
		if !ApplyRoxiChoices(g, []RoxiChoice{c}) {
			t.Fatal("sync")
		}
		if s := RoxiSnapshot().States[0]; s.Remaining != n || s.Mode != "trial" {
			t.Fatal("budget reset", s)
		}
		flowMatch(t, m, "HY2")
		first.recordResult(true)
		first.release()
	}
	if !ApplyRoxiChoices(g, []RoxiChoice{c}) || RoxiSnapshot().States[0].Mode != "observe" {
		t.Fatal("trial restarted")
	}
	flowMatch(t, m, "HY2")
	c.TrialID++
	ApplyRoxiChoices(g, []RoxiChoice{c})
	f := flowMatch(t, m, "DIRECT")
	f.release()
	f.entry.expire(time.Now().Add(11 * time.Minute))
	flowMatch(t, m, "HY2")
	c.Mode = "direct"
	c.TrialID++
	ApplyRoxiChoices(g, []RoxiChoice{c})
	for _, success := range []bool{false, true, false, false} {
		f = flowMatch(t, m, "DIRECT")
		f.recordResult(success)
		f.release()
	}
	ApplyRoxiChoices(g, []RoxiChoice{c})
	flowMatch(t, m, "HY2")
	if !RoxiSnapshot().States[0].Failed {
		t.Fatal("failure forgotten")
	}
	c.TrialID++
	if !ApplyRoxiChoices(g, []RoxiChoice{c}) || RoxiSnapshot().States[0].Failed {
		t.Fatal("new issuance still failed")
	}
}

func TestRoxiChoiceCancellation(t *testing.T) {
	m, c, g := flowSetup(t, "observe")
	f := flowMatch(t, m, "HY2")
	info := &statistic.TrackerInfo{Start: time.Now(), Metadata: m, Rule: "Match", Chain: C.Chain{"HY2"}}
	ctx, ok := RoxiGrant(g, info)
	if !ok {
		t.Fatal("missing authorization")
	}
	pre := &statistic.TrackerInfo{Start: f.entry.created.Add(-1), Metadata: m, Rule: "Match", Chain: C.Chain{"HY2"}}
	if _, ok := RoxiGrant(g, pre); ok {
		t.Fatal("pre-consent tracker allowed")
	}
	if _, ok = RoxiGrant(g-1, info); ok {
		t.Fatal("stale generation")
	}
	original := rules
	rules = append([]C.Rule{flowRemoteRule{common.NewDomain(c.Host, "HY2"), "gfw"}}, original...)
	if _, ok = RoxiGrant(g, info); ok {
		t.Fatal("current remote rule ignored for active connection")
	}
	rules = original
	for i := 0; i < 270; i++ {
		f.ReportRoxi(statistic.RoxiDelivery{ID: "a", Exit: "HY2", Bytes: uint64(i)})
	}
	if n := RoxiSnapshot().Samples; len(n) != 256 || n[0].Bytes != 14 || len(RoxiSnapshot().Samples) != 256 {
		t.Fatal("ring")
	}
	if !ApplyRoxiChoices(g+1, nil) || ctx.Err() == nil || ApplyRoxiChoices(g, []RoxiChoice{c}) {
		t.Fatal("stale authorization")
	}
	f.ReportRoxi(statistic.RoxiDelivery{ID: "b", Exit: "HY2", Bytes: 32000})
	if len(RoxiSnapshot().Samples) != 0 {
		t.Fatal("stale sample reported")
	}
}

func TestRoxiChoiceRejectsStaleSync(t *testing.T) {
	m, c, g := flowSetup(t, "trial")
	a := flowMatch(t, m, "DIRECT")
	a.release()
	old := c
	c.Mode = "observe"
	if !ApplyRoxiChoices(g, []RoxiChoice{c}) {
		t.Fatal("revoke")
	}
	if ApplyRoxiChoices(g, []RoxiChoice{old}) {
		t.Fatal("reopened trial with old token")
	}
	flowMatch(t, m, "HY2")
	c.Mode = "direct"
	c.TrialID++
	if !ApplyRoxiChoices(g, []RoxiChoice{c}) {
		t.Fatal("fresh choice rejected")
	}
	for _, bad := range []string{"localhost", "router.lan", "10.0.0.1", "192.168.0.1", "x.local", "*.example.com", "node.domain.net", "https://target.com"} {
		invalid := c
		invalid.Host = bad
		if ApplyRoxiChoices(g, []RoxiChoice{invalid}) {
			t.Fatal("bad host accepted", bad)
		}
	}
	flowMatch(t, m, "DIRECT")
	// A configuration reload drops all choices. A late PUT from the old
	// controller generation cannot re-authorize a target.
	UpdateRules(rules, nil, ruleProviders)
	if ApplyRoxiChoices(g, []RoxiChoice{c}) {
		t.Fatal("stale generation after reload accepted")
	}
	flowMatch(t, m, "HY2")
}

type roxiPipe struct {
	N.ExtendedConn
	name string
}

func (p roxiPipe) Chains() C.Chain               { return C.Chain{p.name} }
func (p roxiPipe) ProviderChains() C.Chain       { return nil }
func (p roxiPipe) AppendToChains(C.ProxyAdapter) {}
func (p roxiPipe) RemoteDestination() string     { return "8.8.8.8" }

type pipeProxy struct {
	flowProxy
	sent chan string
}

func (p pipeProxy) DialContext(_ context.Context, m *C.Metadata) (C.Conn, error) {
	a, b := net.Pipe()
	go func() {
		defer b.Close()
		b.SetDeadline(time.Now().Add(2 * time.Second))
		buf := make([]byte, 1)
		if _, err := io.ReadFull(b, buf); err == nil {
			p.sent <- p.Name()
			switch buf[0] {
			case 4:
				_, _ = b.Write(make([]byte, 70<<10))
			case 5:
				return // close immediately, no first byte
			case 6:
				_, _ = b.Read(buf) // wait for the client to cancel
			case 7:
				_, _ = b.Write(buf)
			}
		}
	}()
	return roxiPipe{N.NewExtendedConn(a), p.Name()}, nil
}

func TestRoxiAutomaticEarlyClose(t *testing.T) {
	m, c, g := flowSetup(t, "observe")
	setupFlowDNS(t, m.Host, "8.8.8.8", "9.9.9.9")
	prev := Status()
	OnRunning()
	defer status.Store(prev)
	sent := make(chan string, 10)
	for name, p := range proxies {
		proxies[name] = pipeProxy{p.(flowProxy), sent}
	}
	g++
	if !ApplyRoxiAutomatic(g, nil) {
		t.Fatal("start")
	}
	m.DstIP, c.Family = netip.MustParseAddr("8.8.8.8"), "v4"
	relay := func(want string, request ...byte) {
		t.Helper()
		client, server := net.Pipe()
		defer client.Close()
		client.SetDeadline(time.Now().Add(3 * time.Second))
		done := make(chan struct{})
		go func() { defer close(done); Tunnel.HandleTCPConn(server, m.Clone()) }()
		if _, err := client.Write(request); err != nil {
			t.Fatal(err)
		}
		select {
		case exit := <-sent:
			if exit != want {
				t.Fatalf("got %s, want %s", exit, want)
			}
		case <-time.After(3 * time.Second):
			t.Fatal("no request")
		}
		if request[0] != 6 {
			reply, err := io.ReadAll(client)
			if err != nil || (len(reply) == 1) != (request[0] == 7) {
				t.Fatalf("reply %x: %v", reply, err)
			}
		}
		client.Close()
		select {
		case <-done:
		case <-time.After(3 * time.Second):
			t.Fatal("relay hung")
		}
		if len(sent) != 0 {
			t.Fatal("request replayed")
		}
	}
	relay("HY2", 7)
	state := RoxiSnapshot().States[0]
	info, _ := RoxiProbeInfo(g, state.ConnectionID)
	grant, ok := RoxiGrant(g, info)
	if !ok || !BindRoxiProbe(g, info, grant, m.DstIP) {
		t.Fatal("pin")
	}
	c.Mode, c.Slot, c.TrialID = "direct", state.Slot, 1
	if !ApplyRoxiAutomatic(g, []RoxiChoice{c}) {
		t.Fatal("automatic direct")
	}
	relay("DIRECT", 6)
	relay("DIRECT", 6) // two cancellations must not retire a choice
	relay("DIRECT", 5)
	relay("DIRECT", 7) // even a small response resets the streak
	relay("DIRECT", 5)
	relay("DIRECT", 6)          // neutral
	relay("DIRECT", 5, 1, 2, 3) // peer may close mid-write
	if st := RoxiSnapshot().States[0]; st.Mode != "observe" || !st.Failed {
		t.Fatalf("did not retire after two early closes: %+v", st)
	}
	relay("HY2", 7)
}

func TestRoxiChoiceRealRelay(t *testing.T) {
	m, c, g := flowSetup(t, "observe")
	setupFlowDNS(t, m.Host, "8.8.8.8", "9.9.9.9")
	prevStatus := Status()
	OnRunning()
	defer status.Store(prevStatus)
	sent := make(chan string, 10)
	for name, proxy := range proxies {
		proxies[name] = pipeProxy{proxy.(flowProxy), sent}
	}
	c.Family = "v4"
	m.DstIP = netip.MustParseAddr("8.8.8.8")
	relay := func(want string) {
		t.Helper()
		client, router := net.Pipe()
		defer client.Close()
		client.SetDeadline(time.Now().Add(3 * time.Second))
		done := make(chan struct{})
		go func() { defer close(done); Tunnel.HandleTCPConn(router, m.Clone()) }()
		if _, err := client.Write([]byte{4}); err != nil {
			t.Fatal(err)
		}
		if _, err := io.ReadFull(client, make([]byte, 70<<10)); err != nil {
			t.Fatal(err)
		}
		client.Close()
		select {
		case <-done:
		case <-time.After(3 * time.Second):
			t.Fatal("relay hung")
		}
		if len(sent) != 1 || <-sent != want {
			t.Fatalf("wrong or duplicated request; want %s", want)
		}
	}
	relay("HY2")
	flowPin(t, m, g)
	c.Mode = "trial"
	c.TrialID++
	if !ApplyRoxiChoices(g, []RoxiChoice{c}) {
		t.Fatal("trial rejected")
	}
	for i := 0; i < 3; i++ {
		relay("DIRECT")
	}
	relay("HY2")
	got := RoxiSnapshot()
	if got.States[0].Mode != "observe" || len(got.Samples) != 5 {
		t.Fatalf("%+v", got)
	}
	for i, exit := range []string{"HY2", "DIRECT", "DIRECT", "DIRECT", "HY2"} {
		s := got.Samples[i]
		if s.Exit != exit || s.Bytes != 70<<10 || s.T64Ms == 0 || s.Host != m.Host || s.Family != "v4" || (i > 0 && s.TrialID != c.TrialID) {
			t.Fatal(i, s)
		}
	}
	c.TrialID++
	if !ApplyRoxiChoices(g, []RoxiChoice{c}) {
		t.Fatal("new issuance")
	}
	attempts := make(chan struct{}, 10)
	proxies["DIRECT"] = blockedFlow{flowProxy{name: "DIRECT", kind: C.Direct}, attempts, false}
	relay("HY2")
	relay("HY2")
	if len(attempts) != 2 || !RoxiSnapshot().States[0].Failed {
		t.Fatal("unexpected direct retries", len(attempts))
	}

	// Automatic mode observes even a transfer that opened and closed
	// between controller polls. A spent ID cannot authorize a second probe.
	g++
	if !ApplyRoxiAutomatic(g, nil) {
		t.Fatal("automatic rejected")
	}
	relay("HY2")
	got = RoxiSnapshot()
	if len(got.States) != 1 || len(got.Samples) != 1 || got.States[0].Slot == 0 || got.States[0].ConnectionID != got.Samples[0].ID {
		t.Fatalf("first flow %+v", got)
	}
	id := got.States[0].ConnectionID
	if statistic.DefaultManager.Get(id) != nil {
		t.Fatal("test flow still active")
	}
	info, auto := RoxiProbeInfo(g, id)
	if !auto || info == nil || info.Metadata.ProcessPath != m.ProcessPath {
		t.Fatal("missing closed flow")
	}
	grant, ok := RoxiGrant(g, info)
	if !ok || !BindRoxiProbe(g, info, grant, m.DstIP) {
		t.Fatal("short flow not granted")
	}
	if _, ok := RoxiGrant(g, info); ok {
		t.Fatal("replayed probe")
	}
	c.Slot = got.States[0].Slot
	c.TrialID++
	if !ApplyRoxiAutomatic(g, []RoxiChoice{c}) {
		t.Fatal("automatic trial")
	}
	proxies["DIRECT"] = pipeProxy{flowProxy{name: "DIRECT", kind: C.Direct}, sent}
	relay("DIRECT")
	if !ApplyRoxiChoices(g+1, nil) || grant.Err() == nil || ApplyRoxiAutomatic(g, nil) {
		t.Fatal("revocation")
	}
	relay("HY2")
	if len(RoxiSnapshot().States) != 0 {
		t.Fatal("still discovering")
	}
}

type literalNode struct{ flowProxy }

func (literalNode) Addr() string { return "9.9.9.9:443" }

func TestRoxiAutomaticBurst(t *testing.T) {
	m, _, g := flowSetup(t, "observe")
	g++
	if !ApplyRoxiAutomatic(g, nil) {
		t.Fatal("start")
	}
	proxies["HY2"] = literalNode{proxies["HY2"].(flowProxy)}
	guard := flowMatch(t, m, "HY2")
	guard.ReportRoxi(statistic.RoxiDelivery{Exit: "HY2", Bytes: 70 << 10, T64Ms: 5, ID: "large"})
	for i := 0; i < 300; i++ {
		guard.ReportRoxi(statistic.RoxiDelivery{Exit: "HY2", Bytes: 300})
	}
	if samples := RoxiSnapshot().Samples; len(samples) != 1 || samples[0].ID != "large" {
		t.Fatal("tiny transfers displaced measurable samples")
	}
	node := m.Clone()
	node.DstIP = netip.MustParseAddr("9.9.9.9")
	if flowMatch(t, node, "HY2") != nil {
		t.Fatal("node IP allowed")
	}
	done := make(chan *roxiFlow, 64)
	for i := 0; i < 64; i++ {
		go func() { _, rule, _ := match(m.Clone(), C.RuleMatchHelper{}); f, _ := rule.(*roxiFlow); done <- f }()
	}
	for i := 0; i < 64; i++ {
		f := <-done
		if f == nil || f.entry != guard.entry {
			t.Fatal("duplicate slot")
		}
		f.release()
	}
	for i := 0; i < 132; i++ {
		mm := m.Clone()
		mm.Host = fmt.Sprintf("new%d.example.com", i)
		flowMatch(t, mm, "HY2").release()
	}
	if guard.entry.open != 1 || guard.entry.ctx.Err() != nil {
		t.Fatal("evicted busy flow")
	}
	guard.remember(&statistic.TrackerInfo{Metadata: m, Start: time.Now().Add(-61 * time.Second), Rule: "Match", Chain: C.Chain{"HY2"}})
	if guard.entry.fresh(time.Now()) {
		t.Fatal("long connection reused")
	}
	guard.release()
	guard.entry.lastSeen = time.Now().Add(-31 * time.Minute)
	if len(RoxiSnapshot().States) != 127 || guard.entry.ctx.Err() == nil {
		t.Fatal("idle retention")
	}
}

func TestRoxiAutomaticAddressScope(t *testing.T) {
	for _, tc := range []struct {
		host, ip         string
		port             uint16
		key, family, pin string
	}{
		{"", "8.8.8.8", 443, "8.8.8.8", "v4", "8.8.8.8"},
		{"", "::ffff:8.8.8.8", 8443, "8.8.8.8:8443", "v4", "8.8.8.8"},
		{"", "2606:4700:4700::1111", 443, "2606:4700:4700::1111", "v6", "2606:4700:4700::1111"},
		{"", "2606:4700:4700::1111", 65535, "[2606:4700:4700::1111]:65535", "v6", "2606:4700:4700::1111"},
		{"cdn.example.org", "", 80, "cdn.example.org:80", "unknown", "8.8.8.8"},
	} {
		t.Run(tc.key, func(t *testing.T) {
			m, c, g := flowSetup(t, "observe")
			setupFlowDNS(t, "cdn.example.org", "8.8.8.8", "9.9.9.9")
			g++
			if !ApplyRoxiAutomatic(g, nil) {
				t.Fatal("no automatic generation")
			}
			m.Host, m.DstPort = tc.host, tc.port
			if tc.ip != "" {
				m.DstIP = netip.MustParseAddr(tc.ip)
			}
			f := flowMatch(t, m, "HY2")
			if f == nil || f.key.host != tc.key {
				t.Fatal("unmatched endpoint not observed under its canonical key")
			}
			f.remember(&statistic.TrackerInfo{Start: time.Now(), Metadata: m, Rule: "Match", Chain: C.Chain{"HY2"}})
			f.release()
			state := RoxiSnapshot().States[0]
			if state.Host != tc.key || state.ConnectionID == "" {
				t.Fatalf("missing origin: %+v", state)
			}
			info, auto := RoxiProbeInfo(g, state.ConnectionID)
			grant, ok := RoxiGrant(g, info)
			if !auto || !ok || !BindRoxiProbe(g, info, grant, netip.MustParseAddr(tc.pin)) {
				t.Fatal("pin failed")
			}
			c.Host, c.Slot, c.Mode, c.Family, c.TTLSecs = tc.key, state.Slot, "direct", tc.family, 7*24*60*60
			if !ApplyRoxiAutomatic(g, []RoxiChoice{c}) {
				t.Fatal("automatic choice rejected")
			}
			f = flowMatch(t, m, "DIRECT")
			if dst, _ := f.dialTarget(context.Background(), m); dst == nil || dst.Host != "" || dst.DstPort != tc.port || dst.DstIP.String() != tc.pin {
				t.Fatalf("wrong pinned endpoint: %+v", dst)
			}
			other := m.Clone()
			if other.DstPort == 443 {
				other.DstPort = 80
			} else {
				other.DstPort = 443
			}
			if dst, _ := f.dialTarget(context.Background(), other); dst != nil {
				t.Fatal("issued dial reused on a different port")
			}
			flowMatch(t, other, "HY2").release()
			other = m.Clone()
			other.ProcessPath = "another.exe"
			flowMatch(t, other, "HY2").release()
			f.release()
			if ttl := time.Until(f.entry.until); ttl < 6*24*time.Hour || ttl > 7*24*time.Hour {
				t.Fatalf("choice lifetime %v", ttl)
			}
		})
	}
}

func TestRoxiAutomaticRejectsIneligibleEndpoints(t *testing.T) {
	m, c, g := flowSetup(t, "observe")
	setupFlowDNS(t, "cdn.example.org", "8.8.8.8", "9.9.9.9")
	for _, host := range []string{"8.8.8.8", "8.8.8.8:80", "cdn.example.org:80"} {
		c.Host = host
		if ApplyRoxiChoices(g, []RoxiChoice{c}) {
			t.Fatal("passive target outside automatic mode", host)
		}
	}
	proxies["HY2"] = literalNode{proxies["HY2"].(flowProxy)}
	g++
	if !ApplyRoxiAutomatic(g, nil) {
		t.Fatal("no automatic generation")
	}
	m.Host = ""
	for _, addr := range []string{"127.0.0.1", "10.0.0.1", "169.254.169.254", "198.18.0.2", "::1", "fe80::11", "fd00::1", "9.9.9.9", "::ffff:9.9.9.9"} {
		m.DstIP = netip.MustParseAddr(addr)
		if f := flowMatch(t, m, "HY2"); f != nil {
			t.Fatal("non-public or proxy node observed", addr)
		}
	}
	m.DstIP = netip.MustParseAddr("8.8.8.8")
	for _, edit := range []func(*C.Metadata){
		func(v *C.Metadata) { v.DstPort = 0 },
		func(v *C.Metadata) { v.Host = "cdn.example.org"; v.DstPort = 8443 },
		func(v *C.Metadata) { v.SniffHost = "cdn.example.org" },
		func(v *C.Metadata) { v.Type = C.INNER },
		func(v *C.Metadata) { v.SpecialRules = "special" },
		func(v *C.Metadata) { v.ProcessPath = "" },
		func(v *C.Metadata) { v.NetWork = C.UDP },
	} {
		other := m.Clone()
		edit(other)
		if flowMatch(t, other, "HY2") != nil {
			t.Fatalf("unqualified flow observed %+v", other)
		}
	}
	original := rules
	for _, action := range []string{"DIRECT", "HY2"} {
		cidr, _ := common.NewIPCIDR("8.8.8.8/32", action)
		rules = append([]C.Rule{cidr}, original...)
		if flowMatch(t, m, action) != nil {
			t.Fatal("overrode an explicit rule")
		}
	}
	if len(RoxiSnapshot().States) != 0 {
		t.Fatal("allocated slot for ineligible traffic")
	}
}

func TestRoxiAutomaticRetiresSupersededPins(t *testing.T) {
	m, c, g := flowSetup(t, "observe")
	g++
	if !ApplyRoxiAutomatic(g, nil) {
		t.Fatal("no epoch")
	}
	record := func() (*statistic.TrackerInfo, context.Context) {
		t.Helper()
		f := flowMatch(t, m, "HY2")
		f.remember(&statistic.TrackerInfo{Start: time.Now(), Metadata: m.Clone(), Rule: "Match", Chain: C.Chain{"HY2"}})
		f.release()
		info, _ := RoxiProbeInfo(g, RoxiSnapshot().States[0].ConnectionID)
		grant, ok := RoxiGrant(g, info)
		if !ok {
			t.Fatal("no grant")
		}
		return info, grant
	}
	stale, oldGrant := record()
	m.DstIP = netip.MustParseAddr("8.8.8.8")
	current, grant := record()
	if !BindRoxiProbe(g, current, grant, m.DstIP) {
		t.Fatal("new pin failed")
	}
	if ok, _ := BindRoxiProbeResult(g, stale, oldGrant, netip.MustParseAddr("1.1.1.1")); ok {
		t.Fatal("superseded probe replaced newer pin")
	}
	s := RoxiSnapshot().States[0]
	if s.Pin != "8.8.8.8" || s.Family != "v4" {
		t.Fatalf("missing or wrong pin %+v", s)
	}
	c.Slot, c.Mode, c.Family = s.Slot, "direct", s.Family
	if !ApplyRoxiAutomatic(g, []RoxiChoice{c}) {
		t.Fatal("direct")
	}
	f := flowMatch(t, m, "DIRECT")
	m.DstIP = netip.MustParseAddr("1.1.1.1")
	flowMatch(t, m, "HY2").release()
	f.ReportRoxi(statistic.RoxiDelivery{ID: "old", Exit: "DIRECT", T64Ms: 100})
	f.release()
	report := RoxiSnapshot()
	s = report.States[0]
	if s.Mode != "observe" || !s.Failed || s.Pin != "" || len(report.Samples) != 0 || f.grant.Err() == nil {
		t.Fatal("changed IP kept the old choice", s)
	}
	if ok, _ := BindRoxiProbeResult(g, current, grant, netip.MustParseAddr("8.8.8.8")); ok {
		t.Fatal("consumed grant was reusable")
	}
	// Invalidation can race a promotion based on the preceding snapshot.
	c.TrialID++
	if !ApplyRoxiAutomatic(g, []RoxiChoice{c}) {
		t.Fatal("stale choice disrupted unrelated synchronizations")
	}
	if s := RoxiSnapshot().States[0]; s.Mode != "observe" || s.TrialID != c.TrialID-1 || !s.Failed {
		t.Fatalf("unbound choice became active: %+v", s)
	}
	m.DstIP = netip.MustParseAddr("8.8.8.8")
	flowMatch(t, m, "HY2").release()
}

func TestRoxiAutomaticFreshDNSOverridesPriorChoice(t *testing.T) {
	m, _, g := flowSetup(t, "observe")
	seed := RoxiSeed{Host: m.Host, Process: m.ProcessPath, Family: "unknown", Pin: "8.8.8.8", ExpiresMs: time.Now().Add(72 * time.Hour).UnixMilli()}
	for _, addr := range []string{"8.8.4.4", "9.9.9.9", "192.168.0.1"} {
		g++
		setupFlowDNS(t, m.Host, addr, "9.9.9.9")
		if !ApplyRoxiRemembered(g, []RoxiSeed{seed}) {
			t.Fatal("restore")
		}
		f := flowMatch(t, m, "DIRECT")
		p := blockedFlow{flowProxy{name: "DIRECT", kind: C.Direct}, make(chan struct{}, 1), false}
		if f.dialOnce(context.Background(), p, m) != nil || len(p.entered) != 0 {
			t.Fatal("attempted a blocked or unpinned address")
		}
		f.release()
		s := RoxiSnapshot().States[0]
		if s.Mode != "observe" || !s.Failed || s.Pin != "" {
			t.Fatal("stale DNS left a remembered choice active", addr, s)
		}
		flowMatch(t, m, "HY2").release()
	}
}

func TestRoxiAutomaticScope(t *testing.T) {
	m, c, g := flowSetup(t, "observe")
	if ApplyRoxiAutomatic(g, nil) || ApplyRoxiAutomatic(g+1, []RoxiChoice{c}) {
		t.Fatal("changed automatic grant without fresh epoch")
	}
	g++
	if !ApplyRoxiAutomatic(g, nil) {
		t.Fatal("automatic")
	}
	orig := rules
	for _, early := range []C.Rule{common.NewDomain(m.Host, "DIRECT"), common.NewDomain(m.Host, "HY2"), flowRemoteRule{common.NewDomain(c.Host, "HY2"), "gfw"}, flowRemoteRule{common.NewDomain(c.Host, "DIRECT"), "cn-domain"}} {
		rules = append([]C.Rule{early}, orig...)
		if flowMatch(t, m, early.Adapter()) != nil {
			t.Fatal("overrode fixed rule")
		}
	}
	rules = orig
	for _, bad := range []string{"router.local", "localhost", "node.domain.net", "10.0.0.1"} {
		mm := m.Clone()
		mm.Host = bad
		if flowMatch(t, mm, "HY2") != nil {
			t.Fatal(bad)
		}
	}
	if len(RoxiSnapshot().States) != 0 {
		t.Fatal("unexpected observations")
	}
	f := flowMatch(t, m, "HY2")
	if f == nil {
		t.Fatal("unmatched not observed")
	}
	f.release()
	c.Slot = RoxiSnapshot().States[0].Slot
	c.Mode = "trial"
	for n := 0; n < 128; n++ {
		mm := m.Clone()
		mm.Host = fmt.Sprintf("file%d.example.com", n)
		flowMatch(t, mm, "HY2").release()
	}
	if len(RoxiSnapshot().States) != 128 {
		t.Fatal("bad capacity")
	}
	if !ApplyRoxiAutomatic(g, []RoxiChoice{c}) || len(RoxiSnapshot().States) != 128 {
		t.Fatal("stale update created entry")
	}
	f = flowMatch(t, m, "HY2")
	f.release()
	if f.entry.slot == c.Slot || !ApplyRoxiAutomatic(g, []RoxiChoice{c}) || f.entry.mode != "observe" {
		t.Fatal("reused eviction")
	}
	UpdateRules(orig, nil, nil)
	if ApplyRoxiAutomatic(g, nil) || ApplyRoxiAutomatic(g+1, nil) {
		t.Fatal("global mode")
	}
}

type blockedFlow struct {
	flowProxy
	entered chan struct{}
	block   bool
}

func (p blockedFlow) DialContext(ctx context.Context, m *C.Metadata) (C.Conn, error) {
	p.entered <- struct{}{}
	if p.block {
		<-ctx.Done()
	}
	return nil, context.DeadlineExceeded
}

func TestRoxiChoicePinnedAndCancelled(t *testing.T) {
	m, c, g := flowSetup(t, "observe")
	c.Mode = "direct"
	c.TrialID++
	if !ApplyRoxiChoices(g, []RoxiChoice{c}) {
		t.Fatal("direct")
	}
	flowMatch(t, m, "HY2")
	flowPin(t, m, g)
	f := flowMatch(t, m, "DIRECT")
	setupFlowDNS(t, m.Host, "8.8.4.4", "9.9.9.9")
	if dst, _ := f.dialTarget(context.Background(), m); dst != nil {
		t.Fatal("reused pin across IPs")
	}
	setupFlowDNS(t, m.Host, "8.8.8.8", "8.8.8.8")
	if dst, _ := f.dialTarget(context.Background(), m); dst != nil {
		t.Fatal("node address")
	}
	setupFlowDNS(t, m.Host, "8.8.8.8", "9.9.9.9")
	if dst, _ := f.dialTarget(context.Background(), m); dst == nil || dst.Host != "" || dst.DstIP.String() != "8.8.8.8" {
		t.Fatal("unknown IP family rejected")
	}
	p := blockedFlow{flowProxy{name: "DIRECT", kind: C.Direct}, make(chan struct{}, 1), true}
	done := make(chan C.Conn, 1)
	go func() { done <- f.dialOnce(context.Background(), p, m) }()
	select {
	case <-p.entered:
	case <-time.After(time.Second):
		t.Fatal("dial never started")
	}
	ApplyRoxiChoices(g+1, nil)
	select {
	case conn := <-done:
		if conn != nil {
			t.Fatal("revoked connection")
		}
	case <-time.After(time.Second):
		t.Fatal("dial survived revocation")
	}
}

func TestRoxiChoiceRetiresStaleAddress(t *testing.T) {
	m, _, _ := flowSetup(t, "direct")
	setupFlowDNS(t, m.Host, "8.8.4.4", "9.9.9.9")
	p := blockedFlow{flowProxy{name: "DIRECT", kind: C.Direct}, make(chan struct{}, 3), false}
	for i := 0; i < 2; i++ {
		f := flowMatch(t, m, "DIRECT")
		if f.dialOnce(context.Background(), p, m) != nil || len(p.entered) != 0 {
			t.Fatal("attempted connection to a changed address")
		}
		f.release()
	}
	flowMatch(t, m, "HY2")
}

func TestRoxiChoiceRechecksResolvedIP(t *testing.T) {
	_, _, _ = flowSetup(t, "observe")
	cidr, _ := common.NewIPCIDR("1.2.3.0/24", "HY2")
	other, _ := common.NewIPCIDR("4.5.6.7/32", "DIRECT")
	rules = append([]C.Rule{cidr, flowRemoteRule{other, "cn-ip"}}, rules...)
	for _, ip := range []string{"1.2.3.4", "4.5.6.7", "192.168.0.3", "198.18.0.1"} {
		if RoxiAllowsIP(netip.MustParseAddr(ip)) {
			t.Fatal("protected ip", ip)
		}
	}
	if !RoxiAllowsIP(netip.MustParseAddr("8.8.8.8")) {
		t.Fatal("public ip rejected")
	}
}

func TestRoxiChangeOfPinRetiresPriorChoice(t *testing.T) {
	m, c, g := flowSetup(t, "direct")
	f := flowMatch(t, m, "DIRECT")
	s := statistic.RoxiDelivery{ID: "old", Exit: "DIRECT"}
	f.ReportRoxi(s)
	if len(RoxiSnapshot().Samples) != 1 {
		t.Fatal("missing baseline")
	}
	info := &statistic.TrackerInfo{Start: time.Now(), Metadata: m, Rule: "Match", Chain: C.Chain{"HY2"}}
	grant, ok := RoxiGrant(g, info)
	if !ok || BindRoxiProbe(g, info, grant, netip.MustParseAddr("2606:4700:4700::1111")) {
		t.Fatal("changed address accepted without breaking previous streak")
	}
	f.ReportRoxi(s)
	if len(RoxiSnapshot().Samples) != 0 || f.grant.Err() == nil {
		t.Fatal("old samples or pending dials still valid")
	}
	if !ApplyRoxiChoices(g, []RoxiChoice{c}) {
		t.Fatal("sync")
	}
	flowMatch(t, m, "HY2")
}
