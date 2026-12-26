package tunnel

import (
	"time"

	"github.com/metacubex/mihomo/tunnel/statistic"
	"golang.org/x/exp/slices"
)

// Baselines live in the generation-scoped entry and are isolated by stage.
// Only new, independent transfers or complete 4 MiB windows contribute.
// Keep suspect samples out of the median until the comparison is resolved.
type roxiBaseline struct {
	values  [7]uint64
	n, pos  int
	lastEnd int64
	streak  int
	weakest uint64
}

func (b *roxiBaseline) observe(value uint64, page bool, end int64) (sample uint64, degraded bool) {
	b.lastEnd = end
	if b.n >= 3 {
		copyOf := b.values
		slices.Sort(copyOf[:b.n])
		median := copyOf[b.n/2]
		worse := value < median*2/5
		if page {
			worse = value > 2*median && value >= median+100
		}
		if worse {
			if b.streak == 0 || (page && value < b.weakest) || (!page && value > b.weakest) {
				b.weakest = value
			}
			b.streak++
			if b.streak >= 3 {
				b.streak = 0
				return b.weakest, true
			}
			return 0, true
		}
	}
	b.streak = 0
	b.values[b.pos] = value
	b.pos = (b.pos + 1) % len(b.values)
	if b.n < len(b.values) {
		b.n++
	}
	return
}

const (
	roxiPage = iota
	roxiSmall
	roxiBody
	roxiDownload
)

// All callers hold rx. Triggering only reserves a future natural transfer,
// not an active download or an immediate decision to change routes.
func (f *roxiFlow) observeHealth(stage int, value uint64, start, end int64, now time.Time) {
	e := f.entry
	r := &e.check
	page := stage == roxiPage || stage == roxiSmall
	if f.overlap || e.open > 1 || value == 0 || start < e.health[stage].lastEnd || end < start {
		return
	}
	sample, degraded := e.health[stage].observe(value, page, end)
	if sample > 0 && (page || sample > statistic.RoxiSlowRate) {
		if r.reserve(now, sample, stage == roxiBody) {
			r.relative = true
			r.page = page
			r.small = stage == roxiSmall
		}
	} else if !degraded && r.relative && r.page == page && r.small == (stage == roxiSmall) && r.body == (stage == roxiBody) {
		r.clear()
	}
}

func (f *roxiFlow) ReportRoxiDirectRate(rate uint64) {
	if !f.direct || f.trial || f.entry.slot == 0 {
		return
	}
	rx.Lock()
	defer rx.Unlock()
	if f.currentDirectGrant() {
		f.liveWindows = true
		// Windows are sequential even inside one long-lived download.
		now := time.Now()
		f.observeHealth(roxiDownload, rate, now.UnixMilli(), now.UnixMilli(), now)
	}
}

func pageWait(s statistic.RoxiDelivery) (uint64, bool) {
	if s.Stalled || s.EndMs <= s.StartMs || s.Bytes < 4<<10 || s.Bytes >= 512<<10 {
		return 0, false
	}
	if s.Bytes >= 64<<10 {
		return s.T64Ms, true
	}
	return s.T4Ms, false
}

func (f *roxiFlow) keepRetry() {
	if s, ok := rx.seeds[f.key]; ok {
		s.retry, s.attempts = f.entry.check.retry, f.entry.check.attempts
		rx.seeds[f.key] = s
	}
}
