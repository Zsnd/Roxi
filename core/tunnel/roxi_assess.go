package tunnel

import (
	"cmp"
	"math"
	"math/bits"
	"slices"
)

type RoxiOutcome struct {
	Status    string `json:"status"`
	ElapsedMs uint32 `json:"elapsedMs"`
}

type RoxiPair struct {
	Generation uint64      `json:"generation"`
	Direct     RoxiOutcome `json:"direct"`
	HY2        RoxiOutcome `json:"hy2"`
}

type roxiComparison struct {
	Stage   string `json:"stage"`
	DirectN int    `json:"directN"`
	ProxyN  int    `json:"proxyN"`
	Direct  uint64 `json:"direct"`
	Proxy   uint64 `json:"proxy"`
	Family  string `json:"family"`
	Advice  string `json:"advice"`
}

// Sort the caller's scratch space. The midpoint must round down even when
// the two middle values would overflow on addition.
func roxiMedian(values []uint64) uint64 {
	if len(values) == 0 {
		return 0
	}
	slices.Sort(values)
	lo, hi := values[(len(values)-1)/2], values[len(values)/2]
	return lo + (hi-lo)/2
}

func roxiSaturatingAdd(a, b uint64) uint64 {
	if math.MaxUint64-a < b {
		return math.MaxUint64
	}
	return a + b
}

func roxiSaturatingMul(a, b uint64) uint64 {
	hi, lo := bits.Mul64(a, b)
	if hi != 0 {
		return math.MaxUint64
	}
	return lo
}

// Exact floor of 4*x/5, including values near the uint64 limit.
func roxiFourFifths(x uint64) uint64 { return x/5*4 + x%5*4/5 }

func roxiFasterMS(d, p uint64) bool {
	return roxiSaturatingAdd(d, 50) <= p && d <= roxiFourFifths(p)
}

// A TLS hint can open a trial. Only real transfers can confirm an exit.
func roxiHint(pairs []RoxiPair) string {
	if len(pairs) != 5 {
		return "hold"
	}
	var direct, proxy [5]uint64
	failures := 0
	for i, pair := range pairs {
		if pair.HY2.Status != "ok" {
			return "hold"
		}
		switch pair.Direct.Status {
		case "ok":
			direct[i], proxy[i] = uint64(pair.Direct.ElapsedMs), uint64(pair.HY2.ElapsedMs)
		case "timeout", "reset", "changed", "passive":
			failures++
		default:
			return "hold"
		}
	}
	if failures >= 2 {
		return "unreliable"
	}
	if failures != 0 {
		return "hold"
	}
	d, p := roxiMedian(direct[:]), roxiMedian(proxy[:])
	if roxiFasterMS(d, p) {
		return "direct"
	}
	if roxiFasterMS(p, d) {
		return "proxy"
	}
	return "hold"
}

// Each call compares samples for one target and process. Prefer paired
// downloads, then 64/512 KiB transfers, then pages. An unpaired transfer
// cannot displace a paired comparison in another class.
func roxiAssess(samples []roxiSample) roxiComparison {
	fallback := roxiComparison{Stage: "small", Advice: "hold"}
	if len(samples) == 0 {
		return fallback
	}
	// Most targets have only a few samples. Keep these groups on the stack.
	var scratch [3][8]*roxiSample
	groups := [3][]*roxiSample{scratch[0][:0], scratch[1][:0], scratch[2][:0]}
	seen := make(map[string]struct{}, len(samples))
	for i := range samples {
		s := &samples[i]
		if s.ID == "" || s.EndMs <= s.StartMs || (s.BPS|s.T512Ms|s.T64Ms|s.T4Ms == 0 && !s.Stalled) {
			continue
		}
		if _, duplicate := seen[s.ID]; duplicate {
			continue
		}
		// The first measurable record owns its ID even for an unknown exit.
		seen[s.ID] = struct{}{}
		if s.Exit != "HY2" && s.Exit != "DIRECT" {
			continue
		}
		switch {
		case s.BPS > 0:
			groups[0] = append(groups[0], s)
		case s.T512Ms > 0 || s.T64Ms > 0:
			groups[1] = append(groups[1], s)
		default:
			groups[2] = append(groups[2], s)
		}
	}
	for _, group := range groups {
		if len(group) == 0 {
			continue
		}
		c := roxiCompareGroup(group)
		if c.DirectN > 0 && c.ProxyN > 0 {
			return c
		}
		if fallback.ProxyN == 0 && (c.ProxyN > 0 || fallback.DirectN == 0) {
			fallback = c
		}
	}
	return fallback
}

type roxiTransferWindow struct {
	start, end    int64
	bytes, value  uint64
	stage, family string
	n             int
	comparable    bool
}

// Only the latest three windows on each side can vote. Preserve the newest
// usable baseline separately, even if it falls outside the voting window.
type roxiWindowHistory struct {
	recent   [3]roxiTransferWindow
	previous roxiTransferWindow
	next     int
}

func (h *roxiWindowHistory) last() *roxiTransferWindow {
	return &h.recent[(h.next+len(h.recent)-1)%len(h.recent)]
}

func (h *roxiWindowHistory) baseline() *roxiTransferWindow {
	if w := h.last(); w.comparable {
		return w
	}
	if h.previous.comparable {
		return &h.previous
	}
	return nil
}

func (s *roxiSample) assessmentMetric() (string, uint64) {
	switch {
	case s.BPS > 0:
		return "download", s.BPS
	case s.T512Ms > 0:
		return "body", s.T512Ms
	case s.T64Ms > 0:
		return "small", s.T64Ms
	default:
		return "page", s.T4Ms
	}
}

func roxiCompareGroup(group []*roxiSample) roxiComparison {
	slices.SortStableFunc(group, func(a, b *roxiSample) int { return cmp.Compare(a.StartMs, b.StartMs) })
	// Sorted starts and merged overlaps imply strictly increasing ends on
	// each exit. Only its last window can overlap the next sample.
	var windows [2]roxiWindowHistory
	for _, s := range group {
		side := 0
		if s.Exit == "HY2" {
			side = 1
		}
		stage, value := s.assessmentMetric()
		h := &windows[side]
		w := h.last()
		if w.n == 0 || w.end <= s.StartMs {
			if w.comparable {
				h.previous = *w
			}
			h.recent[h.next] = roxiTransferWindow{
				start: s.StartMs, end: s.EndMs, bytes: s.Bytes, value: value, n: 1,
				stage: stage, family: s.Family, comparable: !s.Stalled && value > 0,
			}
			h.next = (h.next + 1) % len(h.recent)
			continue
		}
		w.comparable = w.comparable && stage == "download" && w.stage == stage && !s.Stalled && w.family == s.Family
		w.bytes = roxiSaturatingAdd(w.bytes, s.Bytes)
		if s.EndMs > w.end {
			w.end = s.EndMs
		}
		w.n++
		// The duration is positive. Saturate the signed millisecond span
		// before division even for a range crossing the signed limits.
		duration := uint64(w.end) - uint64(w.start)
		if duration > math.MaxInt64 {
			duration = math.MaxInt64
		}
		w.value = roxiSaturatingMul(w.bytes, 1000) / duration
	}
	result := roxiComparison{Stage: "small", Advice: "hold"}
	base := windows[1].baseline()
	if base == nil {
		base = windows[0].baseline()
	}
	if base == nil {
		return result
	}
	result.Stage, result.Family = base.stage, base.family
	compatible := true
	var values [2][3]uint64
	var counts [2]int
	for side := range windows {
		for _, w := range windows[side].recent {
			if w.n == 0 {
				continue
			}
			if !w.comparable || w.stage != base.stage || w.family != base.family {
				compatible = false
				continue
			}
			values[side][counts[side]] = w.value
			counts[side]++
			compatible = compatible && w.n == base.n
		}
	}
	result.DirectN, result.ProxyN = counts[0], counts[1]
	d, p := values[0][:counts[0]], values[1][:counts[1]]
	result.Direct, result.Proxy = roxiMedian(d), roxiMedian(p)
	if !compatible || len(d) < 2 || len(p) == 0 {
		return result
	}
	// Median sorted both sides. Sparse histories require the worst result
	// to beat even the best opposing result by a larger margin.
	wins := func(left, right []uint64, a, b uint64) bool {
		sparse := len(left) < 3 || len(right) < 3
		if base.stage == "download" {
			worst, best := left[0], right[len(right)-1]
			if sparse {
				return worst >= roxiSaturatingMul(best, 2)
			}
			return worst > best && b <= roxiFourFifths(a)
		}
		worst, best := left[len(left)-1], right[0]
		if sparse {
			return roxiSaturatingMul(worst, 2) <= best && roxiSaturatingAdd(worst, 100) <= best
		}
		return worst < best && roxiFasterMS(a, b)
	}
	if wins(d, p, result.Direct, result.Proxy) {
		result.Advice = "direct"
	} else if wins(p, d, result.Proxy, result.Direct) {
		result.Advice = "proxy"
	}
	return result
}
