package tunnel

import (
	"context"
	"encoding/json"
	"fmt"
	"net/netip"
	"testing"
	"time"

	"github.com/metacubex/mihomo/component/resolver"
	C "github.com/metacubex/mihomo/constant"
	"github.com/metacubex/mihomo/rules/common"
	"github.com/metacubex/mihomo/tunnel/statistic"
)

type unavailableLookup struct {
	resolver.Resolver
	timeout bool
}

func (d unavailableLookup) Invalid() bool { return true }
func (d unavailableLookup) LookupIP(context.Context, string) ([]netip.Addr, error) {
	if d.timeout {
		return nil, context.DeadlineExceeded
	}
	return nil, nil
}

func TestRoxiLongTermTransientDNS(t *testing.T) {
	for _, node := range []bool{false, true} {
		for _, timeout := range []bool{false, true} {
			t.Run(fmt.Sprintf("node=%t/timeout=%t", node, timeout), func(t *testing.T) {
				m, _, g := flowSetup(t, "observe")
				d, n, v6 := resolver.DirectHostResolver, resolver.ProxyServerHostResolver, resolver.DisableIPv6
				t.Cleanup(func() { resolver.DirectHostResolver, resolver.ProxyServerHostResolver, resolver.DisableIPv6 = d, n, v6 })
				resolver.DisableIPv6 = false
				resolver.ProxyServerHostResolver = domesticResolver{}
				resolver.DirectHostResolver = unavailableLookup{timeout: timeout}
				if node {
					resolver.ProxyServerHostResolver = unavailableLookup{timeout: timeout}
				}
				seed := RoxiSeed{Host: m.Host, Process: m.ProcessPath, Family: "unknown", Pin: "8.8.8.8", ExpiresMs: 0}
				if !ApplyRoxiRemembered(g+1, []RoxiSeed{seed}) {
					t.Fatal("restore")
				}
				p := blockedFlow{flowProxy{name: "DIRECT", kind: C.Direct}, make(chan struct{}, 3), false}
				fail := func(ctx context.Context) {
					t.Helper()
					f := flowMatch(t, m, "DIRECT")
					defer f.release()
					if f.dialOnce(ctx, p, m) != nil || len(p.entered) != 0 {
						t.Fatal("attempted unverified direct address")
					}
				}
				fail(context.Background())
				if state := RoxiSnapshot().States[0]; state.Mode != "direct" || state.Failed || state.Pin != seed.Pin {
					t.Fatal("one temporary failure retired a verified destination", state)
				}
				ctx, cancel := context.WithCancel(context.Background())
				cancel()
				fail(ctx)
				fail(context.Background())
				if state := RoxiSnapshot().States[0]; state.Mode != "observe" || !state.Failed || state.Reason != "dns" {
					t.Fatal("repeated failure kept direct", state)
				}
				flowMatch(t, m, "HY2").release()
			})
		}
	}
}

func authorizeAutomaticDirect(t *testing.T, m *C.Metadata, gen uint64, seconds uint32) *roxiEntry {
	t.Helper()
	f := flowMatch(t, m, "HY2")
	if f == nil {
		t.Fatal("no candidate")
	}
	f.remember(&statistic.TrackerInfo{Start: time.Now(), Metadata: m.Clone(), Rule: "Match", Chain: C.Chain{"HY2"}})
	f.release()
	info := f.entry.recent
	grant, ok := RoxiGrant(gen, info)
	if !ok || !BindRoxiProbe(gen, info, grant, netip.MustParseAddr("8.8.8.8")) {
		t.Fatal("cannot bind the live candidate")
	}
	choice := RoxiChoice{Host: f.key.host, Process: f.key.process, Family: f.family, Mode: "direct", TrialID: 1, Slot: f.entry.slot, TTLSecs: seconds}
	if !ApplyRoxiAutomatic(gen, []RoxiChoice{choice}) {
		t.Fatal("choice rejected")
	}
	return f.entry
}

func TestRoxiLongTermChoice(t *testing.T) {
	m, _, g := flowSetup(t, "observe")
	setupFlowDNS(t, m.Host, "8.8.8.8", "9.9.9.9")
	g++
	if !ApplyRoxiAutomatic(g, nil) {
		t.Fatal("begin")
	}
	e := authorizeAutomaticDirect(t, m, g, 0)
	e.expire(time.Now().AddDate(8, 0, 0))
	f := flowMatch(t, m, "DIRECT")
	if target, _ := f.dialTarget(context.Background(), m); target == nil || target.DstIP.String() != "8.8.8.8" {
		t.Fatal("verified direct destination not available")
	}
	f.release()
	other := m.Clone()
	other.Host = "temporary.example.com"
	bounded := authorizeAutomaticDirect(t, other, g, 2)
	bounded.expire(time.Now().Add(3 * time.Second))
	flowMatch(t, other, "HY2").release()
	if !ApplyRoxiAutomatic(g+1, nil) {
		t.Fatal("revoke")
	}
	flowMatch(t, m, "HY2").release()
}

func TestRoxiLongTermRestore(t *testing.T) {
	m, _, g := flowSetup(t, "observe")
	setupFlowDNS(t, m.Host, "8.8.8.8", "9.9.9.9")
	seed := RoxiSeed{Host: m.Host, Process: m.ProcessPath, Family: "unknown", Pin: "8.8.8.8", ExpiresMs: 0}
	if !ApplyRoxiRemembered(g+1, []RoxiSeed{seed}) {
		t.Fatal("restore")
	}
	// The first real request after restart must use the remembered route.
	f := flowMatch(t, m, "DIRECT")
	if target, _ := f.dialTarget(context.Background(), m); target == nil || target.DstIP.String() != seed.Pin {
		t.Fatal("wrong restored destination")
	}
	f.release()
	f.entry.expire(time.Now().AddDate(8, 0, 0))
	for i := 0; i < 2; i++ {
		f = flowMatch(t, m, "DIRECT")
		f.recordResult(false)
		f.release()
	}
	flowMatch(t, m, "HY2").release()
}

func TestRoxiLongTermDoesNotCrowdOutLearning(t *testing.T) {
	m, _, g := flowSetup(t, "observe")
	g++
	if !ApplyRoxiAutomatic(g, nil) {
		t.Fatal("begin")
	}
	host := func(i int) *C.Metadata {
		v := m.Clone()
		v.Host = fmt.Sprintf("d%d.example.com", i)
		return v
	}
	for i := 0; i < 128; i++ {
		authorizeAutomaticDirect(t, host(i), g, 0)
	}
	held := flowMatch(t, host(0), "DIRECT")
	defer held.release()
	flowMatch(t, host(1), "DIRECT").release()
	cold := flowMatch(t, host(128), "HY2")
	if cold == nil {
		t.Fatal("permanent choices blocked all new observations")
	}
	cold.release()
	if len(rx.entries) != 128 || held.entry.ctx.Err() != nil || rx.entries[roxiKey{host(2).Host, m.ProcessPath}] != nil {
		t.Fatal("wrong eviction")
	}
	flowMatch(t, host(1), "DIRECT").release()
}

func TestRoxiLongTermKeepsManualAndTrialExpiry(t *testing.T) {
	m, c, g := flowSetup(t, "direct")
	c.TrialID++
	c.TTLSecs = 0
	if !ApplyRoxiChoices(g, []RoxiChoice{c}) {
		t.Fatal("manual")
	}
	f := flowMatch(t, m, "DIRECT")
	f.release()
	f.entry.expire(time.Now().Add(25 * time.Hour))
	flowMatch(t, m, "HY2")
	g++
	if !ApplyRoxiAutomatic(g, nil) {
		t.Fatal("start")
	}
	e := authorizeAutomaticDirect(t, m, g, 0)
	c.Mode, c.Family, c.Slot = "trial", "unknown", e.slot
	if !ApplyRoxiAutomatic(g, []RoxiChoice{c}) {
		t.Fatal("trial")
	}
	flowMatch(t, m, "DIRECT").release()
	e.expire(time.Now().Add(11 * time.Minute))
	flowMatch(t, m, "HY2").release()
}

type ongoingTracker struct {
	C.Connection
	info *statistic.TrackerInfo
}

func (t ongoingTracker) ID() string                   { return t.info.UUID.String() }
func (t ongoingTracker) Info() *statistic.TrackerInfo { return t.info }
func (t ongoingTracker) Close() error                 { return nil }
func TestRoxiLivePayloadAuthorizesTrialWithoutFakingASample(t *testing.T) {
	m, _, g := flowSetup(t, "observe")
	g++
	if !ApplyRoxiAutomatic(g, nil) {
		t.Fatal("begin")
	}
	m.DstIP = netip.MustParseAddr("8.8.8.8")
	m.Host = ""
	m.DstPort = 8443
	f := flowMatch(t, m, "HY2")
	defer f.release()
	flow := ongoingTracker{info: &statistic.TrackerInfo{Start: time.Now(), Metadata: m, Rule: "Match", Chain: C.Chain{"HY2"}}}
	statistic.DefaultManager.Join(flow)
	defer statistic.DefaultManager.Leave(flow)
	f.remember(flow.Info())
	info, _ := RoxiProbeInfo(g, flow.ID())
	grant, ok := RoxiGrant(g, info)
	if !ok || !BindRoxiProbe(g, info, grant, m.DstIP) {
		t.Fatal("no grant")
	}
	check := func(want bool) {
		t.Helper()
		r := RoxiSnapshot()
		b, _ := json.Marshal(r.States[0])
		var doc struct {
			ActiveData bool `json:"activeData"`
		}
		if json.Unmarshal(b, &doc) != nil || doc.ActiveData != want || len(r.Samples) != 0 {
			t.Fatalf("wrong live delivery state: %s", b)
		}
	}
	flow.info.DownloadTotal.Add(4095)
	check(false)
	flow.info.DownloadTotal.Add(1)
	check(true)
	statistic.DefaultManager.Leave(flow)
	check(false)
}
func TestRoxiRestoreScopedToActualMatch(t *testing.T) {
	m, _, g := flowSetup(t, "observe")
	g++
	seed := RoxiSeed{Host: m.Host, Process: m.ProcessPath, Family: "unknown", Pin: "8.8.8.8", ExpiresMs: time.Now().Add(72 * time.Hour).UnixMilli()}
	if !ApplyRoxiRemembered(g, []RoxiSeed{seed}) || len(RoxiSnapshot().States) != 0 {
		t.Fatal("restore must be dormant")
	}
	if ApplyRoxiRemembered(g, []RoxiSeed{seed}) {
		t.Fatal("replayed snapshot")
	}
	other := m.Clone()
	other.ProcessPath = "another.exe"
	flowMatch(t, other, "HY2").release()
	other = m.Clone()
	other.DstPort = 80
	flowMatch(t, other, "HY2").release()
	// Even prior evidence cannot bypass a higher priority rule.
	prior := rules
	rules = append([]C.Rule{common.NewMatch("HY2")}, rules...)
	if f := flowMatch(t, m, "HY2"); f != nil {
		t.Fatal("overrode an earlier rule")
	}
	rules = prior
	f := flowMatch(t, m, "DIRECT")
	if f == nil || f.pin != netip.MustParseAddr("8.8.8.8") || time.Until(f.entry.until) < 48*time.Hour {
		t.Fatal("not restored on first actual match")
	}
	f.recordResult(false)
	f.recordResult(false)
	f.release()
	flowMatch(t, m, "HY2").release()
	if !ApplyRoxiAutomatic(g+1, nil) {
		t.Fatal("clear")
	}
	flowMatch(t, m, "HY2").release()
}

func TestRoxiRestoreRejectsUnusablePin(t *testing.T) {
	m, _, g := flowSetup(t, "observe")
	for _, s := range []RoxiSeed{
		{m.Host, m.ProcessPath, "unknown", "127.0.0.1", time.Now().Add(time.Hour).UnixMilli()},
		{"8.8.8.8:80", m.ProcessPath, "v4", "9.9.9.9", time.Now().Add(time.Hour).UnixMilli()},
		{m.Host, m.ProcessPath, "unknown", "8.8.8.8", time.Now().Add(8 * 24 * time.Hour).UnixMilli()},
		{m.Host, m.ProcessPath, "unknown", "8.8.8.8", time.Now().Add(-time.Hour).UnixMilli()},
	} {
		g++
		if !ApplyRoxiRemembered(g, []RoxiSeed{s}) {
			t.Fatal("bad cache should never break normal learning")
		}
		flowMatch(t, m, "HY2").release()
		ip := m.Clone()
		ip.Host = ""
		ip.DstPort = 80
		ip.DstIP = netip.MustParseAddr("8.8.8.8")
		flowMatch(t, ip, "HY2").release()
	}
}

func TestRoxiRevisitAfterObservationEviction(t *testing.T) {
	for _, saved := range []bool{false, true} {
		for _, n := range []int{127, 128, 129} {
			t.Run(fmt.Sprintf("%v/%d", saved, n), func(t *testing.T) {
				m, _, g := flowSetup(t, "observe")
				g++
				if saved {
					if !ApplyRoxiRemembered(g, []RoxiSeed{{Host: m.Host, Process: m.ProcessPath, Family: "unknown", Pin: "8.8.8.8"}}) {
						t.Fatal("restore")
					}
				} else {
					if !ApplyRoxiAutomatic(g, nil) {
						t.Fatal("activate")
					}
					authorizeAutomaticDirect(t, m, g, 0)
				}
				flowMatch(t, m, "DIRECT").release()
				for i := 0; i < n; i++ {
					other := m.Clone()
					other.Host = fmt.Sprintf("other%d.example.org", i)
					flowMatch(t, other, "HY2").release()
				}
				f := flowMatch(t, m, "DIRECT")
				f.release()
				if f.pin.String() != "8.8.8.8" {
					t.Fatal("pin lost")
				}
				for i := 0; i < 2; i++ {
					f := flowMatch(t, m, "DIRECT")
					f.recordResult(false)
					f.release()
				}
				for i := 0; i < 129; i++ {
					other := m.Clone()
					other.Host = fmt.Sprintf("later%d.example.org", i)
					flowMatch(t, other, "HY2").release()
				}
				flowMatch(t, m, "HY2").release()
			})
		}
	}
}

func TestRoxiRevokeRemainsVisibleAfterMonitorWinsRace(t *testing.T) {
	m, _, g := flowSetup(t, "observe")
	g++
	if !ApplyRoxiRemembered(g, []RoxiSeed{{Host: m.Host, Process: m.ProcessPath, Family: "unknown", Pin: "8.8.8.8"}}) {
		t.Fatal("restore")
	}
	for i := 0; i < 2; i++ {
		f := flowMatch(t, m, "DIRECT")
		f.recordResult(false)
		f.release()
	}
	if !ApplyRoxiChoices(g+1, nil) {
		t.Fatal("monitor")
	}
	for i := 0; i < 2; i++ {
		if !ApplyRoxiChoices(g+1, nil) {
			t.Fatal("retry")
		}
		body, _ := json.Marshal(RoxiSnapshot())
		var report struct {
			Revoked []struct{ Host, Process string }
		}
		if json.Unmarshal(body, &report) != nil || len(report.Revoked) != 1 || report.Revoked[0].Host != m.Host || report.Revoked[0].Process != m.ProcessPath {
			t.Fatal("lost withdrawal", string(body))
		}
	}
	if !ApplyRoxiAutomatic(g+2, nil) {
		t.Fatal("begin")
	}
	body, _ := json.Marshal(RoxiSnapshot())
	var report struct{ Revoked []any }
	if json.Unmarshal(body, &report) != nil || len(report.Revoked) != 0 {
		t.Fatal("withdrawal leaked between networks")
	}
}

func TestRoxiWithdrawAfterSlotEviction(t *testing.T) {
	m, _, g := flowSetup(t, "observe")
	g++
	if !ApplyRoxiAutomatic(g, nil) {
		t.Fatal("activate")
	}
	e := authorizeAutomaticDirect(t, m, g, 0)
	for i := 0; i < 128; i++ {
		other := m.Clone()
		other.Host = fmt.Sprintf("evict%d.example.org", i)
		flowMatch(t, other, "HY2").release()
	}
	stop := RoxiChoice{Host: m.Host, Process: m.ProcessPath, Family: "unknown", Mode: "observe", Slot: e.slot, TrialID: e.id}
	if !ApplyRoxiAutomatic(g, []RoxiChoice{stop}) {
		t.Fatal("cannot revoke the evicted slot")
	}
	flowMatch(t, m, "HY2").release()
}
