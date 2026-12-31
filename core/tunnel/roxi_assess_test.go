package tunnel

import (
	"math"
	"strconv"
	"testing"

	"github.com/metacubex/mihomo/tunnel/statistic"
)

func TestRoxiAssessHint(t *testing.T) {
	pairs := make([]RoxiPair, 5)
	for _, tc := range []struct {
		d, p uint32
		want string
	}{
		{80, 180, "direct"}, {200, 250, "direct"}, {201, 251, "hold"},
		{60, 100, "hold"}, {350, 400, "hold"}, {220, 75, "proxy"},
	} {
		for i := range pairs {
			pairs[i] = RoxiPair{1, RoxiOutcome{"ok", tc.d}, RoxiOutcome{"ok", tc.p}}
		}
		if h := roxiHint(pairs); h != tc.want {
			t.Errorf("TLS %d/%d: got %s, want %s", tc.d, tc.p, h, tc.want)
		}
	}
	pairs[0].Direct.ElapsedMs = 1
	if roxiHint(pairs) != "proxy" || roxiHint(pairs[:4]) != "hold" || roxiHint(append(pairs, pairs[0])) != "hold" {
		t.Fatal("use the medians of exactly five pairs")
	}
	pairs[0].Direct.Status = "timeout"
	if roxiHint(pairs) != "hold" {
		t.Fatal("one failed probe")
	}
	pairs[1].Direct.Status = "reset"
	if roxiHint(pairs) != "unreliable" {
		t.Fatal("two known direct failures with a working proxy")
	}
	pairs[2].Direct.Status = "unknown"
	if roxiHint(pairs) != "hold" {
		t.Fatal("ambiguous failure")
	}
	pairs[2].Direct.Status, pairs[0].HY2.Status = "ok", "timeout"
	if roxiHint(pairs) != "hold" {
		t.Fatal("proxy also failed")
	}
}

func assessTransfer(start int64, exit string, rate uint64) roxiSample {
	return roxiSample{RoxiDelivery: statistic.RoxiDelivery{
		ID: strconv.FormatInt(start, 10), StartMs: start, EndMs: start + 1000, Exit: exit,
		BPS: rate, Bytes: rate, T64Ms: 40, T512Ms: 140,
	}, Family: "v4"}
}

func assessSeries(d, p uint64) []roxiSample {
	return []roxiSample{
		assessTransfer(2000, "HY2", p), assessTransfer(4000, "HY2", p), assessTransfer(6000, "HY2", p),
		assessTransfer(8000, "DIRECT", d), assessTransfer(10000, "DIRECT", d), assessTransfer(12000, "DIRECT", d),
	}
}

func TestRoxiAssessTransferThresholds(t *testing.T) {
	for _, tc := range []struct {
		d, p         uint64
		full, sparse string
	}{
		{8_000_000, 800_000, "direct", "direct"},
		{800_000, 8_000_000, "proxy", "proxy"},
		{5_000_000, 4_000_000, "direct", "hold"},
		{4_999_999, 4_000_000, "hold", "hold"},
		{399, 200, "direct", "hold"},
		{400, 200, "direct", "direct"},
	} {
		v := assessSeries(tc.d, tc.p)
		if c := roxiAssess(v); c != (roxiComparison{"download", 3, 3, tc.d, tc.p, "v4", tc.full}) {
			t.Errorf("%d/%d: %+v", tc.d, tc.p, c)
		}
		if roxiAssess(v[:3]).Advice != "hold" || roxiAssess(v[2:4]).Advice != "hold" ||
			roxiAssess(v[2:5]).Advice != tc.sparse || roxiAssess(v[1:5]).Advice != tc.sparse {
			t.Errorf("sparse transfer comparison %d/%d", tc.d, tc.p)
		}
	}
	v := assessSeries(8_000_000, 800_000)
	v[4].Stalled = true
	if roxiAssess(v).Advice != "hold" {
		t.Fatal("stalled window")
	}
	v[4].Stalled, v[5].Family = false, "v6"
	if c := roxiAssess(v); c.Advice != "hold" || c.DirectN != 2 {
		t.Fatal("mixed IP families", c)
	}
	v[5].Family, v[5].BPS = "v4", v[0].BPS
	if roxiAssess(v).Advice != "hold" {
		t.Fatal("a winning median must not mask overlapping results")
	}
}

func TestRoxiAssessStages(t *testing.T) {
	v := assessSeries(0, 0)
	for i := range v {
		v[i].T512Ms = 400
		if v[i].Exit == "DIRECT" {
			v[i].T512Ms = 115
		}
	}
	if c := roxiAssess(v); c.Stage != "body" || c.Advice != "direct" {
		t.Fatal(c)
	}
	v[4].T512Ms = 0
	if roxiAssess(v).Advice != "hold" {
		t.Fatal("64 KiB and 512 KiB timings cannot be compared")
	}
	for i := range v {
		v[i].T64Ms, v[i].T512Ms = 0, 0
		v[i].T4Ms = 300
		if v[i].Exit == "DIRECT" {
			v[i].T4Ms = 950
		}
	}
	v = append(v, assessTransfer(17000, "HY2", 9_000_000))
	if c := roxiAssess(v); c.Stage != "page" || c.Advice != "proxy" {
		t.Fatal("one download hid paired pages", c)
	}
	for i := 0; i < 6; i++ {
		v[i].ID += "-page"
	}
	v = append(v[:6], assessSeries(8_000_000, 800_000)...)
	if c := roxiAssess(v); c.Stage != "download" || c.Advice != "direct" {
		t.Fatal("paired downloads take precedence", c)
	}
	for _, tc := range []struct {
		d, p uint64
		want string
	}{{40, 330, "direct"}, {40, 139, "hold"}, {40, 140, "direct"}, {101, 201, "hold"}, {200, 100, "proxy"}} {
		v[0].T4Ms, v[3].T4Ms, v[4].T4Ms = tc.p, tc.d, tc.d
		if c := roxiAssess([]roxiSample{v[0], v[3], v[4]}); c.Advice != tc.want {
			t.Errorf("sparse page %d/%d: %+v", tc.d, tc.p, c)
		}
	}
}

func TestRoxiAssessWindows(t *testing.T) {
	v := assessSeries(8_000_000, 800_000)[:3]
	for i := int64(17); i >= 10; i-- {
		v = append(v, assessTransfer(i, "DIRECT", 1_000_000))
	}
	if c := roxiAssess(v); c.DirectN != 1 || c.Direct != 8_000_000_000/1007 || c.Advice != "hold" {
		t.Fatal("eight parallel streams must form one window", c)
	}
	v = append(v, assessTransfer(1017, "DIRECT", 10_000_000))
	if c := roxiAssess(v); c.DirectN != 2 || c.Advice != "hold" {
		t.Fatal("touching windows remain independent, parallelism must match", c)
	}
	v = []roxiSample{assessTransfer(1000, "DIRECT", 120_000), assessTransfer(3000, "DIRECT", 140_000)}
	if c := roxiAssess(v); c != (roxiComparison{"download", 2, 0, 130_000, 0, "v4", "hold"}) {
		t.Fatal("direct-only history", c)
	}
	v = append(v, assessTransfer(0, "HY2", 0))
	if c := roxiAssess(v); c.Stage != "body" || c.ProxyN != 1 {
		t.Fatal("prefer a usable proxy baseline", c)
	}
	v = assessSeries(400, 200)
	older := assessTransfer(0, "DIRECT", 10)
	older.Stalled = true
	if c := roxiAssess(append(v, older)); c.Advice != "direct" || c.DirectN != 3 {
		t.Fatal("consider the three latest windows per exit", c)
	}
	for i := 0; i < 3; i++ {
		v[i].Stalled = true
	}
	oldProxy := assessTransfer(0, "HY2", 200)
	oldProxy.Family = "v6"
	if c := roxiAssess(append(v, oldProxy)); c.Family != "v6" || c.ProxyN != 0 || c.DirectN != 0 || c.Advice != "hold" {
		t.Fatal("an older baseline cannot be counted as a recent window", c)
	}
}

func TestRoxiAssessFilterOrder(t *testing.T) {
	valid := assessTransfer(1, "DIRECT", 500)
	other := valid
	other.Exit = "other"
	empty := roxiComparison{Stage: "small", Advice: "hold"}
	if c := roxiAssess([]roxiSample{other, valid}); c != empty {
		t.Fatal("duplicate ID with an unknown exit", c)
	}
	tiny, invalid, missing := valid, valid, valid
	tiny.T64Ms, tiny.T512Ms, tiny.BPS, tiny.Bytes = 0, 0, 0, 200
	invalid.EndMs, missing.ID = invalid.StartMs, ""
	if c := roxiAssess([]roxiSample{tiny, invalid, missing, valid, valid}); c.DirectN != 1 || c.Direct != 500 {
		t.Fatal("a missing or unmeasurable sample must not claim an ID", c)
	}
}

func TestRoxiAssessSaturation(t *testing.T) {
	const max = math.MaxUint64
	if roxiMedian(nil) != 0 || roxiMedian([]uint64{max, max - 3}) != max-2 ||
		!roxiFasterMS(max/5*4, max) || roxiFasterMS(max/5*4+1, max) {
		t.Fatal("unsigned median or 4/5 threshold overflow")
	}
	if c := roxiAssess(assessSeries(max, max/5*4)); c.Advice != "direct" {
		t.Fatal("wide download threshold", c)
	}
	if c := roxiAssess(assessSeries(max-1, max/2+2)[2:5]); c.Advice != "hold" {
		t.Fatal("sparse download margin overflow", c)
	}
	a, b := assessTransfer(math.MinInt64, "HY2", max), assessTransfer(0, "HY2", 2)
	a.EndMs = math.MaxInt64
	if c := roxiAssess([]roxiSample{a, b}); c.Proxy != 2 || c.ProxyN != 1 {
		t.Fatal("saturate bytes, scaled rate numerator and elapsed milliseconds", c)
	}
}

func BenchmarkRoxiAssess(b *testing.B) {
	for _, n := range []int{0, 1, 4, 8, 20, 128, 256} {
		b.Run(strconv.Itoa(n), func(b *testing.B) {
			samples := make([]roxiSample, n)
			for i := range samples {
				samples[i] = assessTransfer(int64(2000*i), "HY2", 800_000)
				if i%2 == 0 {
					samples[i].Exit, samples[i].BPS = "DIRECT", 8_000_000
				}
			}
			b.ReportAllocs()
			b.ResetTimer()
			for i := 0; i < b.N; i++ {
				roxiAssess(samples)
			}
		})
	}
}
