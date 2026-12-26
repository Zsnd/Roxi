package statistic

import (
	"testing"
	"time"

	"github.com/metacubex/mihomo/common/buf"
	C "github.com/metacubex/mihomo/constant"
	"github.com/metacubex/mihomo/rules/common"
)

type reportRule struct {
	C.Rule
	received []RoxiDelivery
}

func (r *reportRule) ReportRoxi(s RoxiDelivery) { r.received = append(r.received, s) }

func TestRoxiDeliveryPaths(t *testing.T) {
	m := new(Manager)
	rule := &reportRule{Rule: common.NewMatch("HY2")}
	stream := NewTCPTracker(testStream{chain: C.Chain{"HY2", "DIRECT"}}, m, &C.Metadata{}, rule, 3, 0, true)
	stream.Read(make([]byte, 5))
	data := buf.New()
	defer data.Release()
	stream.ReadBuffer(data)
	_, readers := stream.UnwrapReader()
	readers[0](65536 - 9)
	stream.Close()
	stream.Close()
	stream.FinishRoxi()
	stream.FinishRoxi()
	checkTotals(t, m, 3, 65536, 3, 65536, 0, 0)
	if len(rule.received) != 1 {
		t.Fatal(rule.received)
	}
	got := rule.received[0]
	if got.ID != stream.ID() || got.Exit != "HY2" || got.Bytes != 65536 || got.T64Ms == 0 || got.T512Ms != 0 || got.Stalled {
		t.Fatalf("unexpected delivery: %+v", got)
	}
	NewTCPTracker(testStream{chain: C.Chain{"DIRECT"}}, m, &C.Metadata{Type: C.INNER}, rule, 0, 1, true).Close()
	NewTCPTracker(testStream{chain: C.Chain{"OTHER"}}, m, &C.Metadata{}, rule, 0, 1, true).Close()
	if len(rule.received) != 1 {
		t.Fatal("internal or unknown route recorded")
	}
}

func TestRoxiSmallPage(t *testing.T) {
	r := new(reportRule)
	start := time.Now()
	d := newDelivery(r, "page", "HY2", start, 0)
	d.read(4095, start.Add(8*time.Millisecond))
	d.read(1, start.Add(101*time.Millisecond))
	d.read(100, start.Add(202*time.Millisecond))
	d.close()

	if r.received[0].T4Ms != 101 || r.received[0].T64Ms != 0 {
		t.Fatalf("missing 4 KiB: %+v", r.received[0])
	}
}
func TestRoxiDeliveryTiming(t *testing.T) {
	r := new(reportRule)
	start := time.Now()
	d := newDelivery(r, "a", "DIRECT", start, 0)
	ms := func(n int) time.Time { return start.Add(time.Duration(n) * time.Millisecond) }
	d.read(64<<10, ms(20))
	d.read(448<<10, ms(80))
	d.read(4<<20, ms(580))
	d.read(4<<20, ms(1580))
	d.read(4<<20, ms(1830))
	d.close()
	s := r.received[0]
	if s.T64Ms != 20 || s.T512Ms != 80 || s.BPS != 8<<20 || s.Stalled || s.EndMs-s.StartMs != 1830 || s.Bytes != (512<<10)+(12<<20) {
		t.Fatal(s)
	}
	d = newDelivery(r, "b", "DIRECT", start, 0)
	d.read(64<<10, ms(5))
	d.read(448<<10, ms(24000))
	d.close()
	if !r.received[1].Stalled || r.received[1].BPS != 0 {
		t.Fatal(r.received[1])
	}
	d = newDelivery(r, "c", "HY2", start, 512<<10)
	d.read(80, ms(1))
	d.close()
	if !r.received[2].Stalled || r.received[2].T512Ms != 0 {
		t.Fatal("unknown start used")
	}
}

type progressRule struct {
	reportRule
	signals []uint64
}

func (p *progressRule) ReportRoxiProgress(rate uint64) { p.signals = append(p.signals, rate) }

func TestRoxiLiveSlowWindows(t *testing.T) {
	for _, kind := range []string{"slow", "pause", "fast", "fastSecond", "tiny", "proxy"} {
		t.Run(kind, func(t *testing.T) {
			r := &progressRule{}
			start := time.Now()
			exit := "DIRECT"
			if kind == "proxy" {
				exit = "HY2"
			}
			d := newDelivery(r, "download", exit, start, 0)
			d.read(512<<10, start.Add(time.Second))
			for i := 1; i <= 12; i++ {
				n := int64(100 << 10)
				if kind == "fast" || kind == "fastSecond" && i > 6 {
					n = 500 << 10
				}
				if kind == "tiny" {
					n = 512
				}
				if kind == "pause" && i <= 6 {
					continue
				}
				d.read(n, start.Add(time.Duration(i+1)*time.Second))
				if i < 12 && len(r.signals) != 0 {
					t.Fatal("transient slowdown triggered a recheck")
				}
			}
			if kind == "slow" {
				if len(r.signals) != 1 || r.signals[0] != 100<<10 {
					t.Fatal("missing sustained slowdown", r.signals)
				}
			} else if len(r.signals) != 0 {
				t.Fatal("spurious recheck", r.signals)
			}
			if len(r.received) != 0 {
				t.Fatal("live progress was published as completion")
			}
		})
	}
}

func TestRoxiLongDownloadCanSignalAgain(t *testing.T) {
	r := &progressRule{}
	start := time.Now()
	d := newDelivery(r, "slow", "DIRECT", start, 0)
	d.read(512<<10, start.Add(time.Second))
	for i := 1; i <= 660; i++ {
		d.read(100<<10, start.Add(time.Duration(i+1)*time.Second))
	}
	if len(r.signals) < 2 {
		t.Fatal("long slow download only triggers once")
	}
}

type rateRule struct {
	reportRule
	checked uint64
}

func (r *rateRule) ReportRoxiProxyRate(rate uint64) { r.checked = rate }
func TestRoxiCompareOpenProxyDownload(t *testing.T) {
	r := &rateRule{}
	start := time.Now()
	d := newDelivery(r, "transfer", "HY2", start, 0)
	d.read(512<<10, start.Add(time.Second))
	for i := 1; i <= 8; i++ {
		d.read(1<<20, start.Add(time.Duration(i+1)*time.Second))
	}
	if r.checked != 1<<20 || len(r.received) > 0 {
		t.Fatal("missing in-flight comparison", r.checked)
	}
}
