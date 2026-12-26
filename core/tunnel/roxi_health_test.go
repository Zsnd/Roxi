package tunnel

import (
	"testing"
	"time"

	"github.com/metacubex/mihomo/tunnel/statistic"
)

func TestRoxiRelativeHealth(t *testing.T) {
	for _, kind := range []string{"download", "page", "small", "once", "overlap", "mixed"} {
		t.Run(kind, func(t *testing.T) {
			m, _, g := flowSetup(t, "observe")
			if !ApplyRoxiRemembered(g+1, []RoxiSeed{{Host: m.Host, Process: m.ProcessPath, Family: "unknown", Pin: "8.8.8.8"}}) {
				t.Fatal("restore")
			}
			for i := 0; i < 8; i++ {
				value := uint64(100)
				if i >= 5 && (kind != "once" || i == 5) {
					value = 550
				}
				s := statistic.RoxiDelivery{Exit: "DIRECT", Bytes: 8192, T4Ms: value, StartMs: int64(i)*2000 + 1, EndMs: int64(i+1) * 2000}
				switch kind {
				case "download":
					s.Bytes = 8 << 20
					s.BPS = 20 << 20
					if i >= 5 {
						s.BPS = 1 << 20
					}
				case "overlap":
					if i >= 5 {
						s.StartMs = 1
					}
				case "small", "mixed":
					if kind == "small" || i >= 5 {
						s.Bytes = 128 << 10
						s.T64Ms = value
					}
				}
				f := flowMatch(t, m, "DIRECT")
				f.ReportRoxi(s)
				f.release()
			}
			if kind == "once" || kind == "overlap" || kind == "mixed" {
				flowMatch(t, m, "DIRECT").release()
				return
			}
			c := flowMatch(t, m, "HY2")
			s := statistic.RoxiDelivery{Exit: "HY2", StartMs: 17000, EndMs: 18000, Bytes: 8192, T4Ms: 90}
			if kind == "download" {
				s.BPS = 15 << 20
				s.Bytes = 8 << 20
			}
			if kind == "small" {
				s.Bytes = 128 << 10
				s.T64Ms = 90
			}
			c.ReportRoxi(s)
			c.release()
			st := RoxiSnapshot().States[0]
			if kind == "download" {
				if st.SlowBPS != 1<<20 || st.CheckBPS != 15<<20 {
					t.Fatal("download", st)
				}
			} else if st.SlowMs != 550 || st.CheckMs != 90 {
				t.Fatal("page", st)
			}
		})
	}
}

func TestRoxiLiveRelativeWindows(t *testing.T) {
	m, _, g := flowSetup(t, "observe")
	if !ApplyRoxiRemembered(g+1, []RoxiSeed{{Host: m.Host, Process: m.ProcessPath, Family: "unknown", Pin: "8.8.8.8"}}) {
		t.Fatal("restore")
	}
	f := flowMatch(t, m, "DIRECT")
	for i := 0; i < 5; i++ {
		f.ReportRoxiDirectRate(20 << 20)
	}
	for i := 0; i < 2; i++ {
		f.ReportRoxiDirectRate(3 << 20)
	}
	flowMatch(t, m, "DIRECT").release()
	f.ReportRoxiDirectRate(3 << 20)
	p := flowMatch(t, m, "HY2")
	p.ReportRoxiProxyRate(12 << 20)
	st := RoxiSnapshot().States[0]
	if st.SlowBPS != 3<<20 || st.CheckBPS != 12<<20 {
		t.Fatal("live comparison lost", st)
	}
	p.release()
	f.release()
}

func TestRoxiShortCheckDoesNotConsumeCooldown(t *testing.T) {
	m, _, g := flowSetup(t, "observe")
	if !ApplyRoxiRemembered(g+1, []RoxiSeed{{Host: m.Host, Process: m.ProcessPath, Family: "unknown", Pin: "8.8.8.8"}}) {
		t.Fatal("restore")
	}
	f := flowMatch(t, m, "DIRECT")
	f.ReportRoxiProgress(100 << 10)
	f.release()
	c := flowMatch(t, m, "HY2")
	c.ReportRoxi(statistic.RoxiDelivery{Exit: "HY2", StartMs: 1, EndMs: 2, Bytes: 2048})
	c.release()
	now := time.Now()
	r := &c.entry.check
	if !r.pending || r.retry.Sub(now) > 30*time.Second || !r.use(now).IsZero() {
		t.Fatal("expected brief backoff", r)
	}
	if r.use(now.Add(31 * time.Second)).IsZero() {
		t.Fatal("valid retry was blocked")
	}
	r.inconclusive(now.Add(32 * time.Second))
	if r.use(now.Add(63 * time.Second)).IsZero() {
		t.Fatal("last retry blocked")
	}
	r.inconclusive(now.Add(64 * time.Second))
	r.arm(now.Add(95*time.Second), 100<<10, false)
	if !r.use(now.Add(96 * time.Second)).IsZero() {
		t.Fatal("retry budget exceeded")
	}
	r.arm(now.Add(601*time.Second), 100<<10, false)
	if r.use(now.Add(602 * time.Second)).IsZero() {
		t.Fatal("budget never refilled")
	}
}

func TestRoxiCanceledRecheckReleased(t *testing.T) {
	m, _, g := flowSetup(t, "observe")
	if !ApplyRoxiRemembered(g+1, []RoxiSeed{{Host: m.Host, Process: m.ProcessPath, Family: "unknown", Pin: "8.8.8.8"}}) {
		t.Fatal("restore")
	}
	f := flowMatch(t, m, "DIRECT")
	f.ReportRoxiProgress(100 << 10)
	f.release()
	c := flowMatch(t, m, "HY2")
	c.release() // no tracker on dial error
	if !c.entry.check.pending || c.entry.check.retry.Sub(time.Now()) > 30*time.Second {
		t.Fatal("failed dial consumed ten-minute cooldown")
	}
	if len(RoxiSnapshot().Samples) != 0 {
		t.Fatal("dial error emitted a transfer")
	}
}
