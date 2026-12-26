package tunnel

import (
	"encoding/json"
	"fmt"
	"testing"
	"time"

	"github.com/metacubex/mihomo/tunnel/statistic"
)

func TestRoxiSustainedSlowRecheck(t *testing.T) {
	for _, kind := range []string{"sustained", "fast", "overlap", "stalled", "isolated", "short", "wrongApp", "tooOld"} {
		t.Run(kind, func(t *testing.T) {
			m, _, g := flowSetup(t, "observe")
			if !ApplyRoxiRemembered(g+1, []RoxiSeed{{Host: m.Host, Process: m.ProcessPath, Family: "unknown", Pin: "8.8.8.8"}}) {
				t.Fatal("restore")
			}
			now := time.Now().UnixMilli()
			first := statistic.RoxiDelivery{ID: "a", Exit: "DIRECT", StartMs: now - 100000, EndMs: now - 55000, T512Ms: 1200, BPS: 125000, Bytes: 5 << 20}
			send := func(s statistic.RoxiDelivery) { f := flowMatch(t, m, s.Exit); f.ReportRoxi(s); f.release() }
			send(first)
			second := first
			second.ID = "b"
			second.StartMs = now - 50000
			second.EndMs = now
			switch kind {
			case "fast":
				second.BPS = 2000000
			case "overlap":
				second.StartMs = first.EndMs - 1
			case "stalled":
				second.Stalled = true
			case "short":
				second.BPS = 0
				second.Bytes = 4096
				second.T512Ms = 0
				second.T4Ms = 1
			case "tooOld":
				second.StartMs += 900000
				second.EndMs += 900000
			}
			if kind != "isolated" {
				send(second)
			}
			if kind == "wrongApp" {
				m.ProcessPath = "other.exe"
				flowMatch(t, m, "HY2").release()
				m.ProcessPath = "browser.exe"
			}
			if kind != "sustained" && kind != "wrongApp" {
				flowMatch(t, m, "DIRECT").release()
				return
			}
			check := flowMatch(t, m, "HY2")
			flowMatch(t, m, "DIRECT").release()
			check.ReportRoxi(statistic.RoxiDelivery{ID: "proxy", StartMs: now, EndMs: now + 6000, Exit: "HY2", Bytes: 5 << 20, T512Ms: 300, BPS: 900000})
			check.release()
			b, _ := json.Marshal(RoxiSnapshot())
			var report struct {
				States []struct {
					Host, Process     string
					SlowBPS, CheckBPS uint64
				}
			}
			if err := json.Unmarshal(b, &report); err != nil {
				t.Fatal(err)
			}
			for _, s := range report.States {
				if s.Process == m.ProcessPath && s.SlowBPS == 125000 && s.CheckBPS == 900000 {
					return
				}
			}
			t.Fatal("missing real speed comparison", string(b))
		})
	}
}

func TestRoxiRecheckLateDownloadAndCooldown(t *testing.T) {
	now := time.Now()
	r := roxiRecheck{}
	r.arm(now, 100000, false)
	r.arm(now.Add(5*time.Minute), 120000, false)
	issued := r.use(now.Add(6 * time.Minute))
	if issued.IsZero() || !issued.After(now.Add(8*time.Minute)) {
		t.Fatal("still-slow download did not renew unused comparison or leaves too little time for transfer")
	}
	if !r.use(now.Add(6 * time.Minute)).IsZero() {
		t.Fatal("another connection took the same comparison")
	}
	r.proxy = 900000 // A comparable result retains the normal cooldown.
	r.arm(now.Add(10*time.Minute), 130000, false)
	if !r.use(now.Add(10 * time.Minute)).IsZero() {
		t.Fatal("cooldown bypassed")
	}
	r.arm(now.Add(17*time.Minute), 130000, false)
	if r.use(now.Add(17 * time.Minute)).IsZero() {
		t.Fatal("continued slow download could not recheck")
	}
}

func TestRoxiRecheckParallelAndPhase(t *testing.T) {
	for _, mode := range []string{"parallel", "body", "evicted"} {
		t.Run(mode, func(t *testing.T) {
			m, _, g := flowSetup(t, "observe")
			if !ApplyRoxiRemembered(g+1, []RoxiSeed{{Host: m.Host, Process: m.ProcessPath, Family: "unknown", Pin: "8.8.8.8"}}) {
				t.Fatal("restore")
			}
			first := flowMatch(t, m, "DIRECT")
			switch mode {
			case "parallel":
				second := flowMatch(t, m, "DIRECT")
				first.ReportRoxiProgress(200 << 10)
				second.ReportRoxiProgress(200 << 10)
				flowMatch(t, m, "DIRECT").release()
				second.release()
				first.ReportRoxiProgress(200 << 10)
				flowMatch(t, m, "HY2").release()
				first.release()
			case "body":
				first.ReportRoxi(statistic.RoxiDelivery{Exit: "DIRECT", StartMs: 1, EndMs: 5000, T64Ms: 100, T512Ms: 4100, Bytes: 1 << 20})
				first.release()
				second := flowMatch(t, m, "DIRECT")
				second.ReportRoxi(statistic.RoxiDelivery{Exit: "DIRECT", StartMs: 6000, EndMs: 11000, T64Ms: 100, T512Ms: 4100, Bytes: 1 << 20})
				second.release()
				p := flowMatch(t, m, "HY2")
				p.ReportRoxi(statistic.RoxiDelivery{Exit: "HY2", StartMs: 12000, EndMs: 18000, T64Ms: 100, T512Ms: 600, Bytes: 5 << 20, BPS: 1000000})
				p.release()
				if p.entry.check.proxy != 896<<10 {
					t.Fatalf("must compare shared 64–512 KiB phase, got %d", p.entry.check.proxy)
				}
			case "evicted":
				first.ReportRoxiProgress(120000)
				first.release()
				flowMatch(t, m, "HY2").release()
				for i := 0; i < 128; i++ {
					other := m.Clone()
					other.Host = fmt.Sprintf("recheck%d.example.org", i)
					flowMatch(t, other, "HY2").release()
				}
				again := flowMatch(t, m, "DIRECT")
				again.ReportRoxiProgress(120000)
				again.release()
				flowMatch(t, m, "DIRECT").release()
			}
		})
	}
}

func TestRoxiIdleComparisonLease(t *testing.T) {
	m, _, g := flowSetup(t, "observe")
	if !ApplyRoxiRemembered(g+1, []RoxiSeed{{Host: m.Host, Process: m.ProcessPath, Family: "unknown", Pin: "8.8.8.8"}}) {
		t.Fatal("restore")
	}
	d := flowMatch(t, m, "DIRECT")
	d.ReportRoxiProgress(100 << 10)
	d.release()
	p := flowMatch(t, m, "HY2")
	r := &p.entry.check
	start := time.Now()
	s := statistic.RoxiDelivery{Exit: "HY2", Bytes: 2048, StartMs: 1, EndMs: 2}
	p.ReportRoxiCheck(s, start)
	p.ReportRoxiCheck(statistic.RoxiDelivery{Exit: "HY2", Stalled: true}, start.Add(8*time.Second))
	p.ReportRoxiCheck(statistic.RoxiDelivery{Exit: "HY2", Stalled: true, Bytes: 64}, start.Add(9*time.Second))
	if !r.use(start.Add(10 * time.Second)).IsZero() {
		t.Fatal("early reclaim")
	}
	newToken := r.use(start.Add(16 * time.Second))
	if newToken.IsZero() || newToken == p.comparison {
		t.Fatal("idle comparison held slot")
	}
	s.Bytes = 6 << 20
	s.BPS = 2 << 20
	p.ReportRoxiCheck(s, start.Add(17*time.Second))
	p.ReportRoxiProxyRate(s.BPS)
	p.ReportRoxi(s)
	p.release()
	if r.proxy != 0 || r.candidate != 0 || r.until != newToken {
		t.Fatal("stale owner clobbered comparison")
	}
	if r.use(start.Add(32 * time.Second)).IsZero() {
		t.Fatal("third attempt denied")
	}
	if !r.use(start.Add(50 * time.Second)).IsZero() {
		t.Fatal("retry cap bypassed")
	}
}

func TestRoxiActiveComparisonLease(t *testing.T) {
	m, _, g := flowSetup(t, "observe")
	if !ApplyRoxiRemembered(g+1, []RoxiSeed{{Host: m.Host, Process: m.ProcessPath, Family: "unknown", Pin: "8.8.8.8"}}) {
		t.Fatal("restore")
	}
	d := flowMatch(t, m, "DIRECT")
	d.ReportRoxiProgress(100 << 10)
	d.release()
	p := flowMatch(t, m, "HY2")
	defer p.release()
	r := &p.entry.check
	start := time.Now()
	s := statistic.RoxiDelivery{Exit: "HY2", StartMs: 1, EndMs: 2000}
	for i := 1; i <= 50; i++ {
		s.Bytes += 64 << 10
		now := start.Add(time.Duration(i) * time.Second)
		p.ReportRoxiCheck(s, now)
		if !r.use(now.Add(time.Second)).IsZero() {
			t.Fatal("evicted progressing transfer")
		}
	}
	s.Bytes = 5 << 20
	s.BPS = 750000
	p.ReportRoxiCheck(s, start.Add(51*time.Second))
	p.ReportRoxiCheck(statistic.RoxiDelivery{Exit: "HY2", Stalled: true}, start.Add(59*time.Second))
	if !r.use(start.Add(75*time.Second)).IsZero() || r.proxy != s.BPS {
		t.Fatal("full window lost on idle")
	}
}
